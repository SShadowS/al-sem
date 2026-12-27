//! ⟨TLS-60⟩ `scripts/cdo-slot` (the one CDO slot) and its PreToolUse hook
//! `scripts/claude-hooks/cdo-slot-guard`. Every test uses a slot folder of its
//! own (`CDO_SLOT_DIR`), never the tentacle's.
//!
//! ⟨TLS-89⟩ Only kernel locks decide; files describe: the hold is a flock its
//! holder keeps, a timing is a shared flock its timer keeps, and a process that
//! dies drops its locks. Many tests here kill a holder or a timer outright and
//! check that the next probe sees exactly what the locks say.

const SLOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");

/// ⟨TLS-344⟩ The repository the guard tests run the guard from: a private git
/// repository holding this tree's tracked `scripts/` (as they are on disk), one commit,
/// with `refs/remotes/origin/master` at it. The guard there is origin/master's own copy,
/// so it judges as always, whatever this worktree's branch holds (from the worktree
/// itself it would be a copy being worked on, and refuse more). It stands in for this
/// repository in the tests: their `@REPO@`, their default `cwd`, and the scripts they
/// name through it. Made once per test process, removed when it exits.
pub(crate) fn checkout() -> &'static std::path::Path {
    static ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let tmp = tempfile::Builder::new()
            .prefix("alsem-guard-checkout.")
            .tempdir()
            .unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let _ = tmp.keep();
        extern "C" fn remove() {
            if let Some(d) = ROOT.get() {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        // SAFETY: registers a plain `extern "C"` function with no state.
        unsafe { libc::atexit(remove) };
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let listed = repo_git(src, &["ls-files", "-z", "scripts"]);
        for name in listed.split('\0').filter(|n| !n.is_empty()) {
            let (from, to) = (src.join(name), root.join(name));
            let Ok(meta) = std::fs::symlink_metadata(&from) else {
                continue; // deleted in the worktree: not part of this tree
            };
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            if meta.file_type().is_symlink() {
                std::os::unix::fs::symlink(std::fs::read_link(&from).unwrap(), &to).unwrap();
            } else {
                std::fs::copy(&from, &to).unwrap(); // its mode too
            }
        }
        own_build_hosts(&root);
        repo_git(&root, &["init", "-q", "-b", "master"]);
        repo_git(&root, &["add", "-A", "."]);
        repo_git(&root, &["commit", "-qm", "x"]);
        repo_git(&root, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
        root
    })
}

/// ⟨TLS-494⟩ Points the guard copied to `root` at `<root>/bh` for the build machines, so that no
/// test reads this machine's own marker or addresses. No such folder: server1 is open.
fn own_build_hosts(root: &std::path::Path) {
    let guard = root.join("scripts/claude-hooks/cdo-slot-guard");
    let text = std::fs::read_to_string(&guard).unwrap();
    let real = "\nBUILD_HOSTS = \"/work/.al-sem/build-host\"\n";
    assert_eq!(text.matches(real).count(), 1);
    let own = format!("\nBUILD_HOSTS = \"{}/bh\"\n", root.display());
    std::fs::write(&guard, text.replace(real, &own)).unwrap();
}

/// ⟨TLS-349⟩ cdo-slot's compared set, read from its `SLOT_FILES` array (one path per
/// line, the path first, as scripts/land reads it), as names under `scripts/`. A fixture
/// that copies cdo-slot copies these too, so it never falls behind the set.
pub(crate) fn slot_files() -> Vec<String> {
    let text = std::fs::read_to_string(SLOT).unwrap();
    let names: Vec<String> = text
        .lines()
        .skip_while(|l| *l != "SLOT_FILES=(")
        .skip(1)
        .take_while(|l| *l != ")")
        .map(|l| {
            let path = l.split_whitespace().next().unwrap_or_default();
            path.strip_prefix("scripts/")
                .unwrap_or_else(|| panic!("SLOT_FILES entry outside scripts/: {l:?}"))
                .to_string()
        })
        .collect();
    assert!(names.len() >= 2, "no SLOT_FILES array in {SLOT}: {names:?}");
    names
}

/// The guard in [`checkout`] (origin/master's own copy there).
pub(crate) fn guard_path() -> std::path::PathBuf {
    checkout().join("scripts/claude-hooks/cdo-slot-guard")
}

/// `git -C <root> <args>` with a fixed author; it must succeed. Its stdout.
fn repo_git(root: &std::path::Path, args: &[&str]) -> String {
    let out = scrubbed(std::process::Command::new("git"))
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A slot folder. When it drops, every process whose environment names it
/// (holders, keepers, waiters) is killed. Its watchdog does the same after
/// WATCHDOG with no progress, so a hung test fails instead of holding the CDO
/// slot for hours (TLS-89: one did, 2h43m).
struct Slot(tempfile::TempDir, Watchdog);

// 600 s: it catches hangs, and a landing's load stretched the slowest test past
// 300 s twice in TLS-102's stress run (that test now runs its calls 8 at once).
// ⟨TLS-284⟩ Counted from the test's last finished guard call, not its start: the
// guard table makes ~1,700 calls, each bounded by the guard's own 10 s deadline,
// and a loaded 4-core run took past 600 s in all while every call ended.
const WATCHDOG: std::time::Duration = std::time::Duration::from_secs(600);

/// `cmd` without any slot, Claude or other setting this test process inherited
/// (a landing runs the suite inside its own hold: its token, its tuning, its
/// session), so a slot test gives the same result inside a hold and outside.
/// TLS-115: `crate::clean_env`, so a `BASH_ENV` or gate knob is gone too.
///
/// ⟨TLS-135⟩ It also makes the process [`owned`].
fn scrubbed(mut cmd: std::process::Command) -> std::process::Command {
    crate::clean_env::clean_env(&mut cmd);
    owned(&mut cmd);
    cmd
}

/// ⟨TLS-135⟩ The environment variable that marks every process a test of this
/// process started (and all they start: it is inherited), with this process's
/// PID and start time as its value.
const OWNER_VAR: &str = "ALSEM_SLOT_TEST_OWNER";

/// "<pid>.<start time>" of this test process.
fn owner_mark() -> &'static str {
    static MARK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MARK.get_or_init(|| {
        let me = std::process::id();
        let stat = std::fs::read_to_string(format!("/proc/{me}/stat")).unwrap();
        let start = stat
            .rsplit_once(") ")
            .unwrap()
            .1
            .split(' ')
            .nth(19)
            .unwrap()
            .to_string();
        format!("{me}.{start}")
    })
}

/// The start time of `pid` while it runs (not a zombie); `None` when it does
/// not.
fn live_start_of(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut f = stat.rsplit_once(") ")?.1.split(' ');
    let state = f.next()?;
    let start = f.nth(18)?;
    (state != "Z").then(|| start.to_string())
}

/// The environment variable that tells the test binary it runs as a sentinel
/// ([`slot_test_sentinel`]), with the mark it guards.
const SENTINEL_VAR: &str = "ALSEM_SLOT_TEST_SENTINEL_FOR";

/// ⟨TLS-135⟩ `cmd` will lead a process group of its own (so [`Reap`] ends its
/// whole tree) and carries this test process's [`OWNER_VAR`] mark. The first
/// call starts this process's sentinel: this test binary again, running only
/// [`slot_test_sentinel`], which waits until this test process is gone (killed
/// outright, as by a stopped landing: no `Drop` runs) and then kills every
/// process still carrying the mark. It fails the test loudly when the sentinel
/// does not start (review r18, sol). On 2026-11-27 killed test runs left stub
/// gates whose `cargo` waited on a file for ever, and every real timed acquire
/// waited for that "build".
pub(crate) fn owned(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    static SENTINEL: std::sync::Once = std::sync::Once::new();
    let mark = owner_mark();
    SENTINEL.call_once(|| {
        use std::io::BufRead;
        // A clean environment (TLS-115), unmarked, its own group, so nothing
        // it guards against can end it. Never waited for, by design: it ends
        // only after this process is gone, so it is never this process's
        // zombie.
        #[allow(clippy::zombie_processes)]
        let mut sentinel = crate::clean_env::command(std::env::current_exe().unwrap())
            .args([
                "cdo_slot::slot_test_sentinel",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env_remove(OWNER_VAR)
            .env(SENTINEL_VAR, mark)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .expect("start the slot tests' sentinel");
        // Its ready line, its end without it (EOF), or 60 s: never a hang.
        let out = sentinel.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ready = std::io::BufReader::new(out)
                .lines()
                .map_while(Result::ok)
                // On libtest's "test <name> ... " line: it prints that before
                // the test runs and ends it with the result.
                .any(|l| l.ends_with("SENTINEL READY"));
            let _ = tx.send(ready);
        });
        let ready = rx.recv_timeout(std::time::Duration::from_secs(60));
        assert!(
            ready == Ok(true),
            "the slot tests' sentinel did not start: {ready:?}"
        );
    });
    cmd.process_group(0).env(OWNER_VAR, mark)
}

/// ⟨TLS-135⟩ The sentinel ([`owned`]); run only by it (the test binary with
/// SENTINEL_VAR set). It says it is ready, waits until the process its mark
/// names is gone, then kills every process still carrying the mark, three
/// times over (a process killed while forking may leave a child that the
/// first sweep missed). Best effort, by design: a descendant that cleared its
/// environment (`env -i`) carries no mark and is not reached; [`Reap`]'s
/// group kill covers the processes in a group while the test still runs.
#[test]
#[ignore = "the sentinel process, started by owned()"]
fn slot_test_sentinel() {
    use std::io::Write;
    let Ok(mark) = std::env::var(SENTINEL_VAR) else {
        return;
    };
    let (pid, start) = mark.split_once('.').unwrap();
    let pid: u32 = pid.parse().unwrap();
    println!("SENTINEL READY");
    let _ = std::io::stdout().flush();
    while live_start_of(pid).as_deref() == Some(start) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    for _ in 0..3 {
        kill_with_env(&format!("{OWNER_VAR}={mark}"));
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// SIGKILL to every process whose environment holds exactly `want`
/// (`NAME=value`); the PIDs killed. Verify, then signal, through one pidfd
/// (review r18, sol): the pidfd is opened FIRST, then the process's
/// environment is read through /proc, then a null signal through the pidfd
/// confirms the process the pidfd names still runs (so the PID was not
/// reused in between, and what was read is its own), and only then the kill
/// goes through the same pidfd. A process that cannot be verified is skipped.
fn kill_with_env(want: &str) -> Vec<u32> {
    let me = std::process::id();
    let mut killed = Vec::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        // SAFETY: pidfd_open(2) on a PID read from /proc; -1 when it is gone.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::c_int, 0) } as i32;
        if fd < 0 {
            continue;
        }
        let env = std::fs::read(e.path().join("environ")).unwrap_or_default();
        let marked = env.split(|b| *b == 0).any(|v| v == want.as_bytes());
        // SAFETY: pidfd_send_signal(2) on the pidfd opened above; 0 = no signal.
        let same = marked
            && unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd,
                    0,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            } == 0;
        if same {
            // SAFETY: SIGKILL through the verified pidfd.
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd,
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            if rc == 0 {
                killed.push(pid);
            }
        }
        // SAFETY: closing the pidfd opened above.
        unsafe { libc::close(fd) };
    }
    killed
}

/// SIGKILL to every process whose environment names `dir` as CDO_SLOT_DIR
/// (verified through a pidfd: [`kill_with_env`]).
fn kill_users(dir: &std::path::Path) -> Vec<u32> {
    kill_with_env(&format!("CDO_SLOT_DIR={}", dir.display()))
}

/// ⟨TLS-178⟩ A test's teardown of slot folder `dir`: [`kill_users`] up to
/// three times, 200 ms apart (the sentinel's rule: a keeper or its `$(...)`
/// subshell forked between a sweep's listing and its kill survives that
/// sweep). It sweeps again only after a sweep that killed something: a sweep
/// that finds nothing names no process, and a new one could only be the child
/// of a listed one (review r1, Fable: most tests leave nothing, and a fixed
/// 400 ms was paid by every one). Names what it killed on stderr. Not an
/// assertion: a hold never released is normal in many tests, so there is no
/// list of illegal leftovers; it makes sure a poller (or a keeper inside its
/// 2 s hook window) does not outlive the test.
pub(crate) fn teardown_slot(dir: &std::path::Path) {
    let mut killed = kill_users(dir);
    let mut last = killed.len();
    for _ in 0..2 {
        if last == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        let more = kill_users(dir);
        last = more.len();
        killed.extend(more);
    }
    if !killed.is_empty() {
        eprintln!("cdo_slot teardown: killed {killed:?}");
    }
}

/// ⟨TLS-135 review r18, sol⟩ [`kill_with_env`] kills a process carrying the
/// exact `NAME=value`, and none that carries another value of it or none.
/// The verify-before-signal ORDER (a PID reused between the read and the
/// kill) cannot be forced by a test: the kernel hands out PIDs, and no test
/// can place a new process on a given PID between two syscalls. What is
/// pinned is the selection the order protects.
///
/// Mutation (2026-11-27): the value comparison loosened (any process naming
/// the variable counts; "always true" would kill the host's processes) ->
/// the other-valued sleeper is killed too (red); restored, green.
#[test]
fn kill_with_env_kills_only_the_marked() {
    let value = format!("t135-{}", std::process::id());
    let spawn = |v: Option<&str>| {
        let mut c = crate::clean_env::command("sleep");
        c.arg("60");
        if let Some(v) = v {
            c.env("ALSEM_SLOT_TEST_PROBE", v);
        }
        Reap(owned(&mut c).spawn().unwrap())
    };
    let marked = spawn(Some(&value));
    let other = spawn(Some("t135-other"));
    let plain = spawn(None);
    // Its environment is readable once it runs (`sleep` exec'd).
    until("the sleepers run", &|| {
        [&marked, &other, &plain].iter().all(|r| {
            std::fs::read_to_string(format!("/proc/{}/comm", r.0.id()))
                .is_ok_and(|c| c == "sleep\n")
        })
    });
    let killed = kill_with_env(&format!("ALSEM_SLOT_TEST_PROBE={value}"));
    assert_eq!(killed, vec![marked.0.id()], "killed {killed:?}");
    assert!(
        live_start_of(other.0.id()).is_some(),
        "an other-valued process was killed"
    );
    assert!(
        live_start_of(plain.0.id()).is_some(),
        "an unmarked process was killed"
    );
}

/// ⟨TLS-284⟩ The watchdog ends a test that makes no progress, never one whose
/// guard calls keep ending: under a 6 s watchdog, four guard calls of ~2 s each
/// all answer (none is killed: a killed guard reads `None`, as the guard table
/// did at 600 s under a loaded 4-core pin); with no call, a stand-in process of
/// the slot is killed. ⟨TLS-489⟩ So is one started after that look: the watchdog
/// looked once, and a slow GitHub runner started the stand-in after it.
///
/// Proof (2026-12-10): the limit counted from the start again (`progress`
/// a no-op) -> "a guard call was killed while calls kept ending" (red);
/// restored, green. (2026-12-23): the single look -> "did not end the late
/// process" (red); restored, green.
#[test]
fn cdo_slot_watchdog_counts_from_the_last_progress() {
    // The first guard call's one-time setup, before the limit starts to run.
    guard_path();
    let s = Slot::with_watchdog(
        std::path::Path::new("/tmp"),
        std::time::Duration::from_secs(6),
    );
    let input = serde_json::json!({
        "tool_name": "Bash",
        "session_id": "B",
        "cwd": "/",
        "tool_input": { "command": "true" },
    })
    .to_string();
    for _ in 0..4 {
        let (code, text) = s.guard_raw_env(&input, &[("CDO_SLOT_GUARD_TEST_STALL", "parse:2")]);
        assert_eq!(
            code,
            Some(0),
            "a guard call was killed while calls kept ending: {text}"
        );
    }
    // The first one's end shows that the watchdog has looked; the second starts after that.
    for which in ["first", "late"] {
        let start = std::time::Instant::now();
        let status = stand_in(&s, "sleep", &["60".as_ref()]).0.wait().unwrap();
        assert!(
            status.code().is_none(),
            "no progress, yet the watchdog did not end the {which} process: {status:?} after {:?}",
            start.elapsed()
        );
    }
}

struct Watchdog {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// When the test last made progress (a guard call ended).
    last: std::sync::Arc<std::sync::Mutex<std::time::Instant>>,
}

impl Watchdog {
    fn new(dir: std::path::PathBuf, limit: std::time::Duration) -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let last = std::sync::Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
        let (flag, seen) = (std::sync::Arc::clone(&stop), std::sync::Arc::clone(&last));
        std::thread::spawn(move || {
            // ⟨TLS-489⟩ Once the limit has run out it looks until the test ends: on a slow
            // machine a process can show up after the first look.
            let mut out = false;
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                let first = !out && std::time::Instant::now() >= *seen.lock().unwrap() + limit;
                out |= first;
                let killed = if out { kill_users(&dir) } else { Vec::new() };
                if first || !killed.is_empty() {
                    eprintln!(
                        "cdo_slot watchdog: the test made no progress for {limit:?}; killed {killed:?}"
                    );
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        });
        Watchdog { stop, last }
    }
    /// ⟨TLS-284⟩ Progress: the limit runs again from now. Only a guard call says
    /// so (bounded by the guard's own deadline); a test's wait loops do not.
    fn progress(&self) {
        *self.last.lock().unwrap() = std::time::Instant::now();
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The environment every cdo-slot call of these tests gets: no memory floor,
/// a 1 s poll, no grace wait (a test sets it to test it), and no build name or
/// script that any real process on this machine could have.
const BASE_ENV: [(&str, &str); 5] = [
    ("CDO_SLOT_MEM_MIN_GB", "0"),
    ("CDO_SLOT_POLL_S", "1"),
    ("CDO_SLOT_TIMED_GRACE_S", "0"),
    ("CDO_SLOT_BUILD_NAMES", "tls89-none"),
    ("CDO_SLOT_BUILD_SCRIPTS", "tls89-none"),
];

impl Slot {
    fn new() -> Self {
        Self::new_in(&std::env::temp_dir())
    }
    /// ⟨TLS-135 review r12, Fable⟩ A slot under the repository's `target/`, on
    /// the repository's own filesystem (btrfs on server1, where `/tmp` is
    /// overlay): a lock's key there differs from `stat`'s, and a slot under
    /// `/tmp` never showed it.
    fn on_repo_fs() -> Self {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cdo-slot-tests");
        std::fs::create_dir_all(&base).unwrap();
        Self::new_in(&base)
    }
    fn new_in(base: &std::path::Path) -> Self {
        Self::with_watchdog(base, WATCHDOG)
    }
    /// [`Slot::new_in`] with a watchdog of `limit`.
    fn with_watchdog(base: &std::path::Path, limit: std::time::Duration) -> Self {
        let tmp = tempfile::tempdir_in(base).unwrap();
        let dog = Watchdog::new(tmp.path().join("slot"), limit);
        Slot(tmp, dog)
    }
    fn dir(&self) -> std::path::PathBuf {
        self.0.path().join("slot")
    }
    /// A `cdo-slot <args>` command as Claude session `session`, with BASE_ENV
    /// and then `env` (`CLAUDE_PID` and `CDO_SLOT_TOKEN` only when `env` gives them).
    fn cmd(&self, session: &str, args: &[&str], env: &[(&str, &str)]) -> std::process::Command {
        self.cmd_at(SLOT.as_ref(), session, args, env)
    }
    /// [`Slot::cmd`] with the cdo-slot at `script` (one in a [`link_folder`]).
    fn cmd_at(
        &self,
        script: &std::path::Path,
        session: &str,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> std::process::Command {
        let mut cmd = scrubbed(std::process::Command::new("bash"));
        cmd.arg(script)
            .args(args)
            .env("CDO_SLOT_DIR", self.dir())
            .env("CLAUDE_CODE_SESSION_ID", session);
        for (k, v) in BASE_ENV.iter().chain(env) {
            cmd.env(k, v);
        }
        // ⟨TLS-322⟩ On x86-64: a timed slot is refused elsewhere.
        crate::on_host(&mut cmd, "x86_64");
        cmd
    }
    /// Wait (up to 20 s) until a test pause hook's `paused.<pid>` file appears,
    /// then remove it, so a later wait sees only a new one.
    fn wait_paused(&self) {
        until("a pause hook was reached", &|| {
            let found: Vec<_> = std::fs::read_dir(self.dir())
                .map(|d| {
                    d.flatten()
                        .filter(|e| e.file_name().to_string_lossy().starts_with("paused."))
                        .map(|e| e.path())
                        .collect()
                })
                .unwrap_or_default();
            for p in &found {
                let _ = std::fs::remove_file(p);
            }
            !found.is_empty()
        });
    }
    /// Ends the window of the process a pause hook holds (it waits for this
    /// file, at most its hook's seconds), once the test's steps in it are done.
    fn resume(&self) {
        std::fs::write(self.dir().join("resume"), "").unwrap();
    }
    /// `cdo-slot <args>`, run to its end; (exit, stdout + stderr).
    fn run(&self, session: &str, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let out = self.cmd(session, args, env).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }
    /// `cdo-slot <args>` in the background, its output discarded.
    fn bg(&self, session: &str, args: &[&str], env: &[(&str, &str)]) -> Reap {
        Reap(
            self.cmd(session, args, env)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
    /// `cdo-slot probe`'s decision line.
    fn probe(&self) -> String {
        let (_, text) = self.run("probe", &["probe"], &[]);
        text.lines().next().unwrap_or_default().to_string()
    }
    /// The hook, for a Bash call `command` from session `session`, run in the
    /// repository (the hook input's `cwd`). `@REPO@` in it is the repository,
    /// `@T@` this slot's own temporary folder (TLS-256: script files it reads).
    /// ⟨TLS-344⟩ The repository is [`checkout`], where the guard is origin/master's.
    fn guard(&self, session: &str, command: &str) -> (Option<i32>, String) {
        self.guard_at(session, command, checkout())
    }
    /// [`Slot::guard`] with the hook input's `cwd` at `cwd`.
    fn guard_at(
        &self,
        session: &str,
        command: &str,
        cwd: &std::path::Path,
    ) -> (Option<i32>, String) {
        let command = command
            .replace("@REPO@", &checkout().display().to_string())
            .replace("@T@", &self.0.path().display().to_string());
        let input = serde_json::json!({
            "tool_name": "Bash",
            "session_id": session,
            "cwd": cwd,
            "tool_input": { "command": command },
        });
        self.guard_raw(&input.to_string())
    }
    fn guard_raw(&self, input: &str) -> (Option<i32>, String) {
        self.guard_raw_env(input, &[])
    }
    fn guard_raw_env(&self, input: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
        self.guard_raw_env_at(&guard_path(), input, env)
    }
    /// [`Slot::guard_raw_env`] with the hook at `guard` (a copy in another repository).
    fn guard_raw_env_at(
        &self,
        guard: &std::path::Path,
        input: &str,
        env: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        use std::io::Write;
        let mut cmd = scrubbed(std::process::Command::new(guard));
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .env("CDO_SLOT_DIR", self.dir())
            // ⟨TLS-344⟩ An input with no `cwd` is read from here: the repository.
            .current_dir(checkout())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        self.1.progress();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
    /// The holder PID the status names (a keeper, or a run).
    fn holder(&self) -> Option<i32> {
        std::fs::read_to_string(self.dir().join("status"))
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("holder_pid="))?
            .parse()
            .ok()
    }
    /// Polls (up to POLL_BUDGET) until `status` says free.
    fn wait_free(&self) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < POLL_BUDGET {
            if self.run("probe", &["status"], &[]).0 == Some(0) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        false
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        teardown_slot(&self.dir());
    }
}

/// How long a poll for an expected state may take. Generous on purpose: only a
/// failing run waits it out, and a landing's full suite slows every step
/// (TLS-102: three slot tests failed only inside landings).
const POLL_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a step that must END may take before it counts as hung, where the
/// time is not the property tested (TLS-150: 10-30 s bounds failed under a
/// landing's load). Half the WATCHDOG, so the step's own message comes first.
const HANG: std::time::Duration = std::time::Duration::from_secs(300);

/// ⟨TLS-135⟩ A shell loop that waits until `path` (a shell word, quoted here)
/// exists, polling every 0.05 s, and gives up after 300 s with exit 99: no
/// stub or `bash -c` of these tests waits on a file for ever (a killed test
/// left such loops running for hours, one of them a stub `cargo` that every
/// real timed acquire waited for). No single quote in it: it fits inside a
/// single-quoted `bash -c`.
fn wait_for(path: &str) -> String {
    format!(
        "n=0; until [ -e \"{path}\" ]; do sleep 0.05; n=$((n + 1)); \
         [ $n -lt 6000 ] || exit 99; done"
    )
}

/// Polls `ok` every 50 ms; panics naming `what` after POLL_BUDGET.
fn until(what: &str, ok: &dyn Fn() -> bool) {
    let start = std::time::Instant::now();
    while !ok() {
        assert!(start.elapsed() < POLL_BUDGET, "never: {what}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// ⟨TLS-164⟩ Sets the declared awake clock (`CDO_AWAKE_TEST_CLOCK_FILE`,
/// scripts/awake-clock) at `clock` to `secs`. Atomic: a script never reads a
/// half-written clock.
fn set_awake_clock(clock: &std::path::Path, secs: u64) {
    let tmp = clock.with_extension("w");
    std::fs::write(&tmp, (secs * 1_000_000).to_string()).unwrap();
    std::fs::rename(&tmp, clock).unwrap();
}

/// ⟨TLS-186⟩ The declared clock's naps log (`<clock>.naps`, scripts/awake-clock):
/// one line `<script>:<function> <us>` per nap, what `awake_nap` was given.
fn naps_file(clock: &std::path::Path) -> std::path::PathBuf {
    let mut p = clock.as_os_str().to_owned();
    p.push(".naps");
    p.into()
}

/// The naps log's length now: a byte offset for [`nap_of`].
fn naps_end(clock: &std::path::Path) -> usize {
    std::fs::metadata(naps_file(clock)).map_or(0, |m| m.len() as usize)
}

/// The microseconds of the first nap `caller` (`<script>:<function>`) logged
/// after byte `from`; `None` before one. The log mixes every process and wait
/// under the hook, and grows every 0.05 s: a reader takes the first line of its
/// caller after an offset, never "the last nap".
fn nap_of(clock: &std::path::Path, caller: &str, from: usize) -> Option<u64> {
    let log = std::fs::read(naps_file(clock)).ok()?;
    let tail = String::from_utf8_lossy(log.get(from..)?).into_owned();
    tail.lines()
        .find_map(|l| l.strip_prefix(caller)?.strip_prefix(' ')?.parse().ok())
}

/// Whether child `pid` still runs (a zombie, not yet reaped, has ended).
fn running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|st| st.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
        .unwrap_or(false)
}

/// The PIDs of this slot's keepers of one kind (`b"_keep\0timed\0"` or
/// `b"_keep\0hold\0"`). Only the keeper itself: each `$(...)` it runs forks a
/// subshell with the same command line and environment for a moment, and a
/// count by command line alone saw two (TLS-102's landing).
fn keepers(s: &Slot, kind: &[u8]) -> Vec<i32> {
    let want = format!("CDO_SLOT_DIR={}", s.dir().display());
    let is_keeper = |p: i32| {
        let cmd = std::fs::read(format!("/proc/{p}/cmdline")).unwrap_or_default();
        let env = std::fs::read(format!("/proc/{p}/environ")).unwrap_or_default();
        cmd.ends_with(kind) && env.split(|b| *b == 0).any(|v| v == want.as_bytes())
    };
    let parent = |p: i32| -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?;
        stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
    };
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse::<i32>().ok())
        .filter(|&p| is_keeper(p) && !parent(p).is_some_and(is_keeper))
        .collect()
}

/// The hook's answers for `cmds` from session `who`, in order, 8 calls at a
/// time: each call is its own python and bash, and one after another the guard
/// test's ~400 passed its watchdog under a landing's load (TLS-102).
fn guard_many(s: &Slot, who: &str, cmds: &[&str]) -> Vec<(Option<i32>, String)> {
    guard_many_at(s, who, cmds, checkout())
}

/// [`guard_many`] with the hook input's `cwd` at `cwd`.
fn guard_many_at<S: AsRef<str> + Sync>(
    s: &Slot,
    who: &str,
    cmds: &[S],
    cwd: &std::path::Path,
) -> Vec<(Option<i32>, String)> {
    let size = cmds.len().div_ceil(8).max(1);
    std::thread::scope(|sc| {
        let parts: Vec<_> = cmds
            .chunks(size)
            .map(|part| {
                sc.spawn(move || {
                    part.iter()
                        .map(|c| s.guard_at(who, c.as_ref(), cwd))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

/// A process that sleeps 3600 s: a stand-in for a bound process. Reap ends it at
/// the test's end. TLS-277: 600 s was too short; cdo_slot_guard_reads_scripts ran
/// 609 s under load, its bound process ended, and the timed hold lifted mid-test.
fn sleeper() -> Reap {
    Reap(
        owned(std::process::Command::new("sleep").arg("3600"))
            .spawn()
            .unwrap(),
    )
}

/// ⟨TLS-370⟩ Ends the slot's one hold as its keeper's end does (a bind gone):
/// TERM to the hold keeper, then no hold. `release` refuses while a timing runs
/// in the hold, so a row that ends a hold under a timing hand-states it so.
fn end_hold_by_its_keeper(s: &Slot, session: &str) {
    let st = std::process::Command::new("kill")
        .args(["-TERM", &hold_keeper(s, session).to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    until("the hold ended", &|| s.probe().starts_with("held=0"));
}

/// The one hold keeper of `session` (its environment names the session).
fn hold_keeper(s: &Slot, session: &str) -> i32 {
    let want = format!("CLAUDE_CODE_SESSION_ID={session}");
    let k: Vec<i32> = keepers(s, b"_keep\0hold\0")
        .into_iter()
        .filter(|p| {
            std::fs::read(format!("/proc/{p}/environ"))
                .unwrap_or_default()
                .split(|b| *b == 0)
                .any(|v| v == want.as_bytes())
        })
        .collect();
    assert_eq!(
        k.len(),
        1,
        "precondition: one hold keeper of session {session}"
    );
    k[0]
}

/// A stand-in process of slot `s` (a build, a build script, a lock holder): its
/// output goes nowhere and its environment names the slot folder, so the
/// slot's cleanup ends it and every child it started (a killed `bash -c
/// "sleep 600; true"` leaves its `sleep`, which nextest reported as a leak).
fn stand_in(s: &Slot, program: impl AsRef<std::ffi::OsStr>, args: &[&std::ffi::OsStr]) -> Reap {
    Reap(
        scrubbed(std::process::Command::new(program))
            .args(args)
            .env("CDO_SLOT_DIR", s.dir())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    )
}

/// ⟨TLS-90⟩ A spawned process (a waiter, a stand-in) that is killed and reaped
/// when it drops, so a failing assertion cannot leak it. ⟨TLS-135⟩ With its
/// process group: a process started through [`scrubbed`] (or with
/// `process_group(0)`) leads a group of its own, and the drop kills that whole
/// group first, so nothing it started (a stub cargo waiting on a file, a
/// `bash -c` loop) outlives the test. A test process killed outright runs no
/// `Drop`: the slot's sentinel covers that case ([`Slot::new`]).
pub(crate) struct Reap(pub(crate) std::process::Child);

/// ⟨TLS-90⟩ The one way the slot tests spawn a waiter: `acquire <owner> <reason>
/// --wait` as session `session`, polling every `poll` seconds with memory floor
/// `mem` GB, held in [`Reap`].
fn waiter(s: &Slot, owner: &str, reason: &str, session: &str, poll: &str, mem: &str) -> Reap {
    s.bg(
        session,
        &["acquire", owner, reason, "--wait"],
        &[("CDO_SLOT_MEM_MIN_GB", mem), ("CDO_SLOT_POLL_S", poll)],
    )
}

impl std::ops::Deref for Reap {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Reap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for Reap {
    fn drop(&mut self) {
        // Its group first (when it leads one), but only while the child is not
        // reaped (alive or a zombie): until then no other process can have its
        // pid, so no other group its number. `WNOWAIT` looks without reaping.
        let pid = self.0.id();
        // SAFETY: a zeroed siginfo for waitid to fill.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: waitid on this test's own child, reaping nothing.
        let unreaped = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        } == 0;
        if unreaped {
            // SAFETY: SIGKILL to this test's own child's process group.
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// ⟨TLS-90⟩ A waiter from [`waiter`] (the helper every slot test uses) is gone
/// after a panic in the test that spawned it.
///
/// Mutation: `Reap::drop` without the kill, and `try_wait` for `wait` (a plain
/// `wait` would block on the live waiter) -> "the waiter outlived the panic" (red).
#[test]
fn reap_ends_a_waiter_when_the_test_panics() {
    let s = Slot::new();
    let (code, text) = s.run("A", &["acquire", "a", "hold"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let pid = std::sync::Mutex::new(0u32);
    let r = std::panic::catch_unwind(|| {
        let w = waiter(&s, "w", "leak", "B", "1", "0");
        *pid.lock().unwrap() = w.id();
        panic!("a failing assertion");
    });
    assert!(r.is_err(), "precondition: the closure panicked");
    let pid = *pid.lock().unwrap();
    assert!(pid != 0, "precondition: the waiter was spawned");
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "the waiter {pid} outlived the panic"
    );
}

/// The PIDs of live processes whose environment carries `mark` as
/// [`OWNER_VAR`].
fn marked(mark: &str) -> Vec<u32> {
    let want = format!("{OWNER_VAR}={mark}");
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok())
        .filter(|p| {
            std::fs::read(format!("/proc/{p}/environ"))
                .unwrap_or_default()
                .split(|b| *b == 0)
                .any(|v| v == want.as_bytes())
        })
        .collect()
}

/// The child half of [`killed_test_leaves_no_process_behind`] (run only by
/// it): a gate whose stub `cargo fmt` waits on a file that never comes, as the
/// leaked gates of 2026-11-27 did. It writes its owner mark and slot folder to
/// `TLS135_LEAK_OUT`, then `ready` once the stub waits, then waits to be killed.
#[test]
#[ignore = "run by killed_test_leaves_no_process_behind"]
fn killed_test_child() {
    let Ok(out) = std::env::var("TLS135_LEAK_OUT") else {
        return;
    };
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let never = s.0.path().join("never");
    let never_s = never.display().to_string();
    let _g = Reap(
        gate_cmd(
            &s,
            &gate,
            &script,
            &[],
            &[("TLS135_HOLD", never_s.as_str())],
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap(),
    );
    until("the stub cargo waits", &|| {
        s.0.path().join("fmt-running").exists()
    });
    std::fs::write(
        &out,
        format!("{}\n{}\nready\n", owner_mark(), s.0.path().display()),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(600));
}

/// ⟨TLS-135⟩ A test process killed outright (SIGKILL: no `Drop` runs, as when
/// a landing or a person stops a test run) leaves no process of its tree:
/// its sentinel ([`owned`]) kills every process that carries its mark. The
/// child test starts a gate whose stub `cargo` waits on a file that never
/// comes; once it waits, the child is killed, and nothing marked by it may
/// remain.
///
/// Mutation (2026-11-27): the sentinel's kill loop dropped (it exits once the
/// test process is gone) -> the gate and its stub cargo survive (red);
/// restored, green. Re-proved on the Rust sentinel (review r18): its sweeps
/// dropped (`0..0`) -> the same (red); restored, green.
#[test]
fn killed_test_leaves_no_process_behind() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("child");
    let mut child = Reap(
        scrubbed(std::process::Command::new(std::env::current_exe().unwrap()))
            .args([
                "cdo_slot::killed_test_child",
                "--exact",
                "--ignored",
                "--test-threads=1",
            ])
            .env("TLS135_LEAK_OUT", &out)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the child test's gate waits", &|| {
        std::fs::read_to_string(&out).is_ok_and(|t| t.ends_with("ready\n"))
    });
    let text = std::fs::read_to_string(&out).unwrap();
    let mut lines = text.lines();
    let mark = lines.next().unwrap().to_string();
    let slot_tmp = std::path::PathBuf::from(lines.next().unwrap());
    assert!(
        marked(&mark).len() >= 2,
        "precondition: the child's gate and its stub run: {:?}",
        marked(&mark)
    );
    // SIGKILL: no Drop in the child runs.
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    until("nothing of the killed test is left", &|| {
        marked(&mark).is_empty()
    });
    let _ = std::fs::remove_dir_all(slot_tmp);
}

/// The live PIDs (zombies excluded) whose environment names `dir` as
/// CDO_SLOT_DIR: keepers, waiters, pollers, stand-ins.
fn users(dir: &std::path::Path) -> Vec<u32> {
    let want = format!("CDO_SLOT_DIR={}", dir.display());
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok())
        .filter(|p| {
            live_start_of(*p).is_some()
                && std::fs::read(format!("/proc/{p}/environ"))
                    .unwrap_or_default()
                    .split(|b| *b == 0)
                    .any(|v| v == want.as_bytes())
        })
        .collect()
}

/// ⟨TLS-178⟩ A keeper ends when its test process ends (cdo-slot's keeper hook
/// `CDO_SLOT_TEST_KEEPER_OWNER`, `knap`), in every wait it has. The owner is a
/// stand-in, named by assignment (its own `<pid>.<start>`, not this test
/// process's, so no sentinel and no Drop is what ends the keepers): a bounded
/// poller naming slot `s`, so the count of `s`'s processes counts a poller too.
/// Slot `s` gets an unbound hold (the keeper's endless branch: no bind, no
/// Claude PID); slot `g` a keeper held in its go wait (the acquire paused
/// before its go: CDO_SLOT_TEST_PAUSE_HOLDGO_S). Before: all alive. The
/// stand-in killed: every keeper ends, and once the paused acquire is gone,
/// nothing names either slot. The `until` budget is an observation limit, not
/// a correctness window (a keeper notices within one 2 s nap). The start-time
/// comparison (a reused PID keeps no keeper) cannot be forced by a test: no
/// proof is claimed for it.
///
/// Mutations (2026-12-03, TLS-178): `knap` made `nap "$1"` with the hook set
/// -> "never: both keepers ended with their owner" after 61 s (red); only the
/// go wait's `knap 0.2` back to `nap 0.2` -> the same (red; re-run with the
/// 600 s pause, see the CHANGELOG). Each restored, green (4 s).
#[test]
fn a_keeper_ends_when_its_test_owner_ends() {
    let s = Slot::new();
    let g = Slot::new();
    let never = s.0.path().join("never");
    let owner = Reap(
        scrubbed(std::process::Command::new("bash"))
            .args(["-c", &wait_for(&never.display().to_string())])
            .env("CDO_SLOT_DIR", s.dir())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let start = live_start_of(owner.id()).expect("the stand-in owner runs");
    let mark = format!("{}.{start}", owner.id());
    let hook = ("CDO_SLOT_TEST_KEEPER_OWNER", mark.as_str());
    let (code, text) = s.run("A", &["acquire", "t178", "endless"], &[hook]);
    assert_eq!(code, Some(0), "{text}");
    let paused = g.bg(
        "B",
        &["acquire", "t178", "go wait"],
        // 600 s, not 60 (Fable r1): a pause that ends by itself inside the
        // 60 s `until` lets a broken go wait reach its end loop's knap, and
        // the break could read green.
        &[hook, ("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "600")],
    );
    g.wait_paused();
    let hold = b"_keep\0hold\0";
    assert_eq!(
        keepers(&s, hold).len(),
        1,
        "precondition: the endless keeper"
    );
    assert_eq!(
        keepers(&g, hold).len(),
        1,
        "precondition: the go-waiting keeper"
    );
    assert!(
        users(&s.dir()).contains(&owner.id()),
        "precondition: the poller is counted: {:?}",
        users(&s.dir())
    );
    // Its whole group (the poll's `sleep` too): Reap's drop.
    drop(owner);
    until("both keepers ended with their owner", &|| {
        keepers(&s, hold).is_empty() && keepers(&g, hold).is_empty()
    });
    // The paused acquire is the test's own, not a keeper: it ends here.
    drop(paused);
    // `until`: a killed group's last `sleep 0.05` may be listed for an instant.
    until("nothing names either slot", &|| {
        users(&s.dir()).is_empty() && users(&g.dir()).is_empty()
    });
}

/// The admission tokens left in slot `s`'s `admit/` folder (none when it has none).
fn admit_files(s: &Slot) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(s.dir().join("admit"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// ⟨TLS-350⟩ A keeper starts only for an admitted acquire of its own slot folder.
/// A real acquire's keeper consumed its token (none is left); the hold released,
/// a hand `_keep hold` with that keeper's own CS_* environment refuses (exit 6,
/// "not admitted"), takes nothing and leaves no keeper. A token of folder `s`,
/// whose writer lives, admits no keeper started for folder `g` (exit 6, nothing in
/// `g`), and `g`'s keeper does not touch it.
///
/// Proof: /work/.al-sem/tools-notes/tls350/proofs.md.
#[test]
fn cdo_slot_a_keeper_starts_only_for_its_admission() {
    let s = Slot::new();
    let (code, text) = s.run("A", &["acquire", "t350", "real"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let hold = b"_keep\0hold\0";
    let k = keepers(&s, hold);
    assert_eq!(k.len(), 1, "precondition: the real keeper");
    let env = std::fs::read(format!("/proc/{}/environ", k[0])).unwrap();
    let copied: Vec<(String, String)> = env
        .split(|b| *b == 0)
        .filter_map(|v| {
            let text = String::from_utf8_lossy(v);
            let (k, v) = text.split_once('=')?;
            k.starts_with("CS_").then(|| (k.to_owned(), v.to_owned()))
        })
        .collect();
    assert!(
        copied.iter().any(|(k, _)| k == "CS_ADMIT"),
        "the keeper got its token: {copied:?}"
    );
    assert_eq!(
        admit_files(&s),
        Vec::<String>::new(),
        "the token was consumed"
    );
    let (code, text) = s.run("A", &["release"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(s.wait_free(), "precondition: released");

    let pairs: Vec<(&str, &str)> = copied
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (code, text) = s.run("A", &["_keep", "hold"], &pairs);
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("not admitted"), "{text}");
    assert_eq!(s.run("probe", &["status"], &[]).0, Some(0), "still free");
    assert!(keepers(&s, hold).is_empty(), "no keeper left");

    // Another folder: a live writer's token in `s`, a keeper for `g`.
    let g = Slot::new();
    let writer = sleeper();
    let start = live_start_of(writer.id()).unwrap();
    let adm = "0123456789abcdef0123456789abcdef";
    std::fs::create_dir_all(s.dir().join("admit")).unwrap();
    std::fs::write(
        s.dir().join("admit").join(adm),
        format!("hold {} {start}\n", writer.id()),
    )
    .unwrap();
    let wpid = writer.id().to_string();
    let ready = g.0.path().join("ready");
    let ready = ready.display().to_string();
    let (code, text) = g.run(
        "A",
        &["_keep", "hold"],
        &[
            ("CS_ADMIT", adm),
            ("CS_WRITER", &wpid),
            ("CS_WRITER_START", &start),
            ("CS_OWNER", "t350"),
            ("CS_REASON", "other folder"),
            ("CS_TOKEN", "t"),
            ("CS_READY", &ready),
        ],
    );
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("not admitted"), "{text}");
    assert_eq!(g.run("probe", &["status"], &[]).0, Some(0), "g still free");
    assert!(keepers(&g, hold).is_empty(), "no keeper in g");
    assert_eq!(admit_files(&s), [adm], "s's token untouched");
}

/// A hand keeper `_keep hold` of slot `s` with token `adm` and writer `wpid`/`wstart`,
/// given at most 30 s: (exit, stderr), exit `None` when it was still running (a keeper
/// admitted against the test's intent waits while its writer lives; killed then).
fn hand_keeper(s: &Slot, adm: &str, wpid: &str, wstart: &str) -> (Option<i32>, String) {
    let ready = s.0.path().join(format!("ready.{adm}"));
    let ready = ready.display().to_string();
    let env = [
        ("CS_ADMIT", adm),
        ("CS_WRITER", wpid),
        ("CS_WRITER_START", wstart),
        ("CS_OWNER", "t350"),
        ("CS_REASON", "hand"),
        ("CS_TOKEN", "t"),
        ("CS_READY", ready.as_str()),
        ("CS_SESSION", ""),
        ("CS_PID", ""),
        ("CS_BIND", ""),
        ("CS_BIND_START", ""),
    ];
    let mut k = Reap(
        s.cmd("A", &["_keep", "hold"], &env)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let start = std::time::Instant::now();
    while k.try_wait().unwrap().is_none() {
        if start.elapsed() > std::time::Duration::from_secs(30) {
            return (None, "still running after 30 s".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut err = String::new();
    std::io::Read::read_to_string(&mut k.stderr.take().unwrap(), &mut err).unwrap();
    (k.try_wait().unwrap().and_then(|st| st.code()), err)
}

/// ⟨TLS-350⟩ The token's own checks, each with the token present in the keeper's
/// folder (hand-stated, so the refusal cannot come from a missing file): a token of
/// the other kind, one naming another writer, one whose writer is dead: each exit 6,
/// "not admitted", nothing taken. And one admission admits one keeper: a valid
/// token admits the first hand keeper (it takes the hold and waits for its go while
/// the writer lives); a second keeper with the same token is refused "not admitted"
/// (exit 6, not the hold lock's 75), because the first consumed it. The writer
/// ended, the first keeper ends and the slot is free.
///
/// Proof: /work/.al-sem/tools-notes/tls350/proofs.md.
#[test]
fn cdo_slot_an_admission_token_is_checked_and_used_once() {
    let s = Slot::new();
    let admit = s.dir().join("admit");
    std::fs::create_dir_all(&admit).unwrap();
    let writer = sleeper();
    let wpid = writer.id().to_string();
    let start = live_start_of(writer.id()).unwrap();
    let other = sleeper();
    let opid = other.id().to_string();
    let ostart = live_start_of(other.id()).unwrap();
    let gone = {
        let mut c = std::process::Command::new("true").spawn().unwrap();
        let pid = c.id();
        c.wait().unwrap();
        pid.to_string()
    };
    for (adm, content, (cw, cs), what) in [
        (
            "11111111111111111111111111111111",
            format!("timed {wpid} {start}\n"),
            (wpid.as_str(), start.as_str()),
            "the other kind",
        ),
        (
            "22222222222222222222222222222222",
            format!("hold {wpid} {start}\n"),
            (opid.as_str(), ostart.as_str()),
            "another writer",
        ),
        (
            "33333333333333333333333333333333",
            format!("hold {gone} 1\n"),
            (gone.as_str(), "1"),
            "a dead writer",
        ),
    ] {
        std::fs::write(admit.join(adm), content).unwrap();
        let (code, text) = hand_keeper(&s, adm, cw, cs);
        assert_eq!(code, Some(6), "{what}: {text}");
        assert!(text.contains("not admitted"), "{what}: {text}");
        assert_eq!(s.run("probe", &["status"], &[]).0, Some(0), "{what}: free");
        assert!(!admit.join(adm).exists(), "{what}: the token was consumed");
    }

    let adm = "44444444444444444444444444444444";
    std::fs::write(admit.join(adm), format!("hold {wpid} {start}\n")).unwrap();
    let ready = s.0.path().join(format!("ready.{adm}"));
    let ready_s = ready.display().to_string();
    let first = s.bg(
        "A",
        &["_keep", "hold"],
        &[
            ("CS_ADMIT", adm),
            ("CS_WRITER", &wpid),
            ("CS_WRITER_START", &start),
            ("CS_OWNER", "t350"),
            ("CS_REASON", "first"),
            ("CS_TOKEN", "t"),
            ("CS_READY", &ready_s),
            ("CS_SESSION", ""),
            ("CS_PID", ""),
            ("CS_BIND", ""),
            ("CS_BIND_START", ""),
        ],
    );
    until("the first keeper took the hold", &|| ready.exists());
    assert_ne!(s.run("probe", &["status"], &[]).0, Some(0), "held");
    let (code, text) = hand_keeper(&s, adm, &wpid, &start);
    assert_eq!(code, Some(6), "the second keeper: {text}");
    assert!(text.contains("not admitted"), "{text}");
    drop(writer);
    until("the first keeper ended with its writer", &|| {
        keepers(&s, b"_keep\0hold\0").is_empty()
    });
    drop(first);
    assert!(s.wait_free(), "free again");
}

/// ⟨TLS-350⟩ Tokens do not pile up. A keeper that never consumed its token (held
/// in its first moment past the spawner's wait: CDO_SLOT_TEST_PAUSE_KEEPER_S with
/// CDO_SLOT_TEST_SPAWN_STEPS=1) leaves none: its spawner removes it. The next
/// spawn sweeps every token, and taken token, whose writer is dead, and keeps one
/// whose writer lives.
///
/// Proof: /work/.al-sem/tools-notes/tls350/proofs.md.
#[test]
fn cdo_slot_admission_tokens_do_not_pile_up() {
    let s = Slot::new();
    let (code, text) = s.run(
        "A",
        &["acquire", "t350", "keeper never starts"],
        &[
            ("CDO_SLOT_TEST_SPAWN_STEPS", "1"),
            ("CDO_SLOT_TEST_PAUSE_KEEPER_S", "60"),
        ],
    );
    assert_ne!(code, Some(0), "{text}");
    assert_eq!(admit_files(&s), Vec::<String>::new(), "{text}");
    assert!(
        keepers(&s, b"_keep\0hold\0").is_empty(),
        "its keeper was ended"
    );

    // A writer that has ended (its PID, reaped; start time "1" matches no process).
    let gone = {
        let mut c = std::process::Command::new("true").spawn().unwrap();
        let pid = c.id();
        c.wait().unwrap();
        pid
    };
    let writer = sleeper();
    let start = live_start_of(writer.id()).unwrap();
    let admit = s.dir().join("admit");
    let dead_tok = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let dead_used = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.used.123";
    let live_tok = "cccccccccccccccccccccccccccccccc";
    std::fs::write(admit.join(dead_tok), format!("hold {gone} 1\n")).unwrap();
    std::fs::write(admit.join(dead_used), format!("hold {gone} 1\n")).unwrap();
    std::fs::write(
        admit.join(live_tok),
        format!("hold {} {start}\n", writer.id()),
    )
    .unwrap();
    // A token's temporary file (write_atomic's name) of a dead writer, and of a live one.
    let dead_tmp = format!("dddddddddddddddddddddddddddddddd.w{gone}.0123456789abcdef");
    let live_tmp = format!(
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee.w{}.0123456789abcdef",
        writer.id()
    );
    std::fs::write(admit.join(&dead_tmp), "hold").unwrap();
    std::fs::write(admit.join(&live_tmp), "hold").unwrap();
    let (code, text) = s.run("A", &["acquire", "t350", "sweeps"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(admit_files(&s), [live_tok.to_owned(), live_tmp], "{text}");
}

/// ⟨TLS-178⟩ The use of the keeper hook, not only the hook: an acquire started
/// the way every slot test starts one (`Slot::cmd`, through
/// `crate::clean_env`) gives its keeper `CDO_SLOT_TEST_KEEPER_OWNER` = this
/// test process's `<pid>.<start>` (read by [`owner_mark`], not by clean_env's
/// own helper). land's command must not carry it: `land_script`'s
/// `land_cmd_carries_no_keeper_hook`.
///
/// Mutation (2026-12-03, TLS-178): the hook's `.env` line in `clean_env()`
/// deleted -> the keeper's environment lacks it (red; the environment probe
/// too: "unset"); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn clean_env_sets_the_keeper_hook() {
    let s = Slot::new();
    let (code, text) = s.run("A", &["acquire", "t178", "unbound"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let k = keepers(&s, b"_keep\0hold\0");
    assert_eq!(k.len(), 1, "precondition: one keeper");
    let env = std::fs::read(format!("/proc/{}/environ", k[0])).unwrap();
    let want = format!("CDO_SLOT_TEST_KEEPER_OWNER={}", owner_mark());
    assert!(
        env.split(|b| *b == 0).any(|v| v == want.as_bytes()),
        "the keeper's environment lacks {want}"
    );
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// The child half of [`teardown_kills_a_poller_its_test_left`] (run
/// only by it): a slot with a bounded poller that carries no sentinel mark
/// (only the slot's teardown reaches it), its slot folder written to
/// `TLS178_TEARDOWN_OUT`; then it returns normally, so `Slot`'s Drop runs.
#[test]
#[ignore = "run by teardown_kills_a_poller_its_test_left"]
fn teardown_child() {
    let Ok(out) = std::env::var("TLS178_TEARDOWN_OUT") else {
        return;
    };
    let s = Slot::new();
    let never = s.0.path().join("never");
    // A plain Child: its drop kills nothing. Unmarked: clean_env, not owned().
    // Never waited for, on purpose: the Slot's teardown is what must end it
    // (this child test process then exits, so no zombie is left behind).
    #[allow(clippy::zombie_processes)]
    let poller = crate::clean_env::command("bash")
        .args(["-c", &wait_for(&never.display().to_string())])
        .env("CDO_SLOT_DIR", s.dir()) // tripwire: unowned on purpose
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    until("the poller runs", &|| {
        users(&s.dir()).contains(&poller.id())
    });
    std::fs::write(&out, format!("{}\n", s.dir().display())).unwrap();
}

/// ⟨TLS-178⟩ A poller a test leaves (alive up to 300 s, so a missing teardown
/// is red whatever the load) does not outlive the test that returns normally:
/// `Slot`'s Drop sweeps its folder ([`teardown_slot`]). One look after the
/// child test ended, no polling: its Drop has run. What it proves is that the
/// teardown sweeps at all; one sweep against up to three is not told apart
/// (a fork between a sweep's listing and its kill cannot be forced), so the
/// later sweeps have no proof of their own.
/// A keeper is not the subject: the keeper hook ends one within 2 s anyway,
/// which would make a keeper-based proof depend on timing.
///
/// Mutation (2026-12-03, TLS-178): `Slot::drop` without `teardown_slot` ->
/// "the child's poller outlived its test" (red); restored, green.
#[test]
fn teardown_kills_a_poller_its_test_left() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("child");
    let status = scrubbed(std::process::Command::new(std::env::current_exe().unwrap()))
        .args([
            "cdo_slot::teardown_child",
            "--exact",
            "--ignored",
            "--test-threads=1",
        ])
        .env("TLS178_TEARDOWN_OUT", &out)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "the child test: {status:?}");
    let slot = std::path::PathBuf::from(std::fs::read_to_string(&out).unwrap().trim_end());
    let left = users(&slot);
    // A red run leaves nothing either.
    kill_users(&slot);
    assert!(
        left.is_empty(),
        "the child's poller outlived its test: {left:?}"
    );
}

/// The sentinel-free owners a slot-test spawn may name (TLS-178): through one
/// of these it is cleaned up when its test ends.
/// Only the ones that give the sentinel's mark (review r1, Fable: `clean_env`
/// alone gives the keeper hook, which ends keepers, not a stub's poller). A
/// spawn left unmarked on purpose says so on its `CDO_SLOT_DIR` line
/// (`// tripwire: unowned on purpose`).
const SPAWN_OWNERS: [&str; 4] = [
    "owned(",
    "private_slot(",
    "scrubbed(",
    "tripwire: unowned on purpose",
];

/// `src` without its full-line `//` comments.
fn code_only(src: &str) -> Vec<&str> {
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect()
}

/// ⟨TLS-178⟩ The `fn`s of `src` (each from its `fn` to the next) that set
/// `CDO_SLOT_DIR` on a command and name none of [`SPAWN_OWNERS`].
fn unowned_slot_spawns(src: &str) -> Vec<String> {
    let code = code_only(src).join("\n");
    let b = code.as_bytes();
    let starts: Vec<usize> = code
        .match_indices("fn ")
        .map(|(i, _)| i)
        .filter(|&i| i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
        .collect();
    let mut bad = Vec::new();
    for (n, &i) in starts.iter().enumerate() {
        let body = &code[i..starts.get(n + 1).copied().unwrap_or(code.len())];
        if body.contains(".env(\"CDO_SLOT_DIR\"") && !SPAWN_OWNERS.iter().any(|o| body.contains(o))
        {
            let name: String = body[3..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            bad.push(name);
        }
    }
    bad
}

/// ⟨TLS-178⟩ The lines of `src` that start a shell loop (`until ` or `while `,
/// with its `do` on the same line or the next) that nothing bounds: no
/// `timeout `, no counter (`-lt `, `n + 1`), not an argument walk (`shift`).
/// A Rust `while` has no `do`.
fn unbounded_shell_polls(src: &str) -> Vec<String> {
    let lines = code_only(src);
    // A shell `do` word at the start of `s` (not `done`).
    let is_do = |s: &str| s == "do" || ["do ", "do\\", "do;"].iter().any(|p| s.starts_with(p));
    lines
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            let next_do = lines
                .get(i + 1)
                .is_some_and(|n| is_do(n.trim_start().trim_start_matches('"')));
            let t = l.trim_end().trim_end_matches('\\').trim_end();
            (l.contains("until ") || l.contains("while "))
                && (l.contains("; do") || t.ends_with(" do") || next_do)
        })
        .filter(|(_, l)| {
            !["timeout ", "-lt ", "n + 1", "shift"]
                .iter()
                .any(|b| l.contains(b))
        })
        .map(|(_, l)| l.trim().to_string())
        .collect()
}

/// ⟨TLS-178⟩ Source tripwires over the four slot test files (other `cli` files
/// hold AL fixtures with `until ...` loops): (a) every `fn` that sets
/// `CDO_SLOT_DIR` on a spawn names an owner ([`SPAWN_OWNERS`]); (b) no shell
/// poll is unbounded (the leaked `on/end` pollers of 2026-11-27/28 were). Text,
/// not behaviour: [`a_keeper_ends_when_its_test_owner_ends`] and
/// [`teardown_kills_a_poller_its_test_left`] are the behavioural
/// guards. Each check is first shown to tell a good snippet from a bad one.
/// (The snippets are written so this file's own text matches neither check.)
///
/// Mutations (2026-12-03, TLS-178): `stand_in`'s `scrubbed(...)` made a plain
/// `std::process::Command::new(program)` -> (a) names `stand_in` (red); the
/// probe test's `wait_for(...)` back to `until [ -e '...' ]; do sleep 0.05;
/// done` -> (b) names that line (red). Each restored, green. After review r1
/// (Fable), with `clean_env` no longer an owner: gate_scripts' `all` step test's
/// `ci-steps all` spawn back to a plain `clean_env::command` -> (a) names it
/// (as `t`, a fixture string's `fn` text; red); restored, green.
#[test]
fn slot_tests_own_their_spawns_and_bound_their_polls() {
    let bad = "fn bad(d: &Path) {\n    // owned( only in a comment\n    \
               Command::new(\"bash\").env(\"CDO_SLOT_DIR\", d).spawn();\n}\n";
    let good = "fn good(d: &Path) {\n    \
                owned(&mut Command::new(\"bash\")).env(\"CDO_SLOT_DIR\", d).spawn();\n}\n";
    assert_eq!(unowned_slot_spawns(bad), ["bad"]);
    assert!(unowned_slot_spawns(good).is_empty());
    let bad = concat!("bash -c 'un", "til [ -e f ]; do sleep 0.05; done'");
    let good = concat!(
        "timeout 300 bash -c 'un",
        "til [ -e f ]; do sleep 0.05; done'"
    );
    assert_eq!(unbounded_shell_polls(bad).len(), 1);
    assert!(unbounded_shell_polls(good).is_empty());
    let bad = concat!("while", " :; do sleep 1; done");
    assert_eq!(unbounded_shell_polls(bad).len(), 1);
    // Review r1 (Fable): a `while [ ... ]` poll, and a `do` on the next line.
    let bad = concat!("whi", "le [ ! -e f ]; do sleep 0.05; done");
    assert_eq!(unbounded_shell_polls(bad).len(), 1);
    let bad = concat!("un", "til [ -e f ]\ndo sleep 0.05\ndone");
    assert_eq!(unbounded_shell_polls(bad).len(), 1);
    // Review r1 (Fable): clean_env alone gives no sentinel mark.
    let bad = "fn cl(d: &Path) {\n    \
               crate::clean_env::command(\"bash\").env(\"CDO_SLOT_DIR\", d).spawn();\n}\n";
    assert_eq!(unowned_slot_spawns(bad), ["cl"]);

    for f in ["cdo_slot", "land_script", "before_after", "gate_scripts"] {
        let path = format!("{}/tests/tooling/{f}.rs", env!("CARGO_MANIFEST_DIR"));
        let src = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            unowned_slot_spawns(&src),
            Vec::<String>::new(),
            "{f}.rs: a fn sets CDO_SLOT_DIR on a spawn that no owner covers"
        );
        assert_eq!(
            unbounded_shell_polls(&src),
            Vec::<String>::new(),
            "{f}.rs: an unbounded shell poll"
        );
    }
}

/// One holder at a time. A takes the slot; A again is "already yours" (exit 4);
/// B sees it held, is refused at once without --wait, waits and times out with
/// it, and may not release it; A releases it and it is free. A script's token
/// (CDO_SLOT_TOKEN) makes a nested acquire from another session share the hold.
///
/// Mutations: the session match dropped from `state` -> A's second acquire
/// waits instead of exit 4; the holder check dropped from `release` -> B frees
/// A's slot.
#[test]
fn cdo_slot_holds_one_session_at_a_time() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["status"], &[]), (Some(0), "free\n".into()));
    let (code, text) = s.run("A", &["acquire", "tools", "measure x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = s.run("A", &["acquire", "tools", "again"], &[]);
    assert_eq!(code, Some(4), "{text}");
    let (code, text) = s.run("B", &["status"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.starts_with("held by tools (measure x) since "),
        "{text}"
    );
    assert!(text.trim_end().ends_with("session A"), "{text}");
    let (code, text) = s.run("B", &["acquire", "engine", "y"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("use --wait"), "{text}");
    let (code, text) = s.run(
        "B",
        &["acquire", "engine", "y", "--wait", "--timeout", "1"],
        &[],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("waiting: held by tools"), "{text}");
    let (code, text) = s.run("B", &["release"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not yours"), "{text}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert_eq!(s.run("B", &["status"], &[]).0, Some(0));

    // A script's token: the hold it took is shared with what it starts.
    let (code, text) = s.run("A", &["acquire", "land", "x"], &[("CDO_SLOT_TOKEN", "t1")]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = s.run(
        "",
        &["acquire", "cdo-gate", "y"],
        &[("CDO_SLOT_TOKEN", "t1")],
    );
    assert_eq!(code, Some(4), "{text}");
    assert_eq!(
        s.run("", &["release"], &[("CDO_SLOT_TOKEN", "t1")]).0,
        Some(0)
    );
    assert_eq!(s.run("B", &["status"], &[]).0, Some(0));
}

/// The slot frees itself, because the kernel drops a dead process's locks:
/// - A hand hold whose Claude process is gone: its keeper ends itself and the
///   slot is free (there is no STALE state any more: nothing has to guess).
/// - A hold bound to a process (`--bind`, which land and cdo-gate use) ends
///   when that process is killed outright, even before it is reaped.
/// - `run` holds the slot in its own process: free after its command succeeds
///   or fails, and when its whole process group is killed.
/// - Too little memory refuses.
///
/// Mutations: the keeper's Claude-PID watch made a sleep -> the dead session's
/// hold never frees (red); the keeper's bind watch made a sleep -> the slot
/// outlives the killed process (red).
#[test]
fn cdo_slot_frees_itself() {
    let s = Slot::new();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let dead = gone.id().to_string();
    let (code, text) = s.run("C", &["acquire", "cron", "z"], &[("CLAUDE_PID", &dead)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(s.wait_free(), "a dead session's hold stayed");

    let mut bound = owned(std::process::Command::new("sleep").arg("600"))
        .spawn()
        .unwrap();
    let pid = bound.id().to_string();
    let (code, text) = s.run("A", &["acquire", "tools", "b", "--bind", &pid], &[]);
    assert_eq!(code, Some(0), "{text}");
    bound.kill().unwrap();
    // Not reaped yet: a zombie is a dead process (review r1, sol).
    let freed = s.wait_free();
    bound.wait().unwrap();
    assert!(freed, "the bound slot outlived its process (a zombie)");

    for (cmd, rc) in [("true", 0), ("false", 1)] {
        let (code, text) = s.run("A", &["run", "tools", "r", "--", cmd], &[]);
        assert_eq!(code, Some(rc), "{cmd}: {text}");
        assert_eq!(s.run("B", &["status"], &[]).0, Some(0), "{cmd}: released");
    }
    // Its own process group: SIGKILL to the group ends `run` and its `sleep`.
    use std::os::unix::process::CommandExt;
    let mut run = s.cmd("A", &["run", "tools", "k", "--", "sleep", "600"], &[]);
    let mut run = run
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = run.id() as i32;
    until("run took the slot", &|| s.holder() == Some(group));
    // SAFETY: SIGKILL to the process group this test created.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    run.wait().unwrap();
    // `wait` reaps only `run`; the group's `sleep` may still hold the lock fd
    // for a moment, so poll as the asserts above do (TLS-300: one read here
    // failed ENG-480's landing on GitHub's loaded runner).
    assert!(s.wait_free(), "a killed run left the slot held");

    let (code, text) = s.run(
        "A",
        &["acquire", "tools", "m"],
        &[("CDO_SLOT_MEM_MIN_GB", "999999")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("free memory below 999999 GB"), "{text}");
}

/// ⟨TLS-322⟩ The slot is taken only with the floor free on the host AND in the
/// container (scripts/mem-floor), the default floor included; an explicit 0 asks for
/// nothing.
#[test]
fn cdo_slot_memory_floor_counts_host_and_container() {
    let s = Slot::new();
    let dir = tempfile::tempdir().unwrap();
    let acquire = |host_gib: u64, container_gib: u64, floor: &str| {
        let at = |f: &str| dir.path().join(f);
        std::fs::write(
            at("meminfo"),
            format!("MemAvailable: {} kB\n", host_gib << 20),
        )
        .unwrap();
        std::fs::write(at("memory.max"), format!("{}\n", 48u64 << 30)).unwrap();
        std::fs::write(
            at("memory.stat"),
            format!("anon {}\nshmem 0\nkernel 0\n", (48 - container_gib) << 30),
        )
        .unwrap();
        s.run(
            "A",
            &["acquire", "tools", "m"],
            &[
                ("CDO_SLOT_MEM_MIN_GB", floor),
                ("CDO_GATE_MEMINFO", at("meminfo").to_str().unwrap()),
                ("CDO_GATE_CGROUP", dir.path().to_str().unwrap()),
            ],
        )
    };
    // Empty: the default, 20 in a 48 GiB container.
    for (host, container, floor, said) in [
        (19, 48, "", "free memory below 20 GB (MemAvailable 19 GB, "),
        (60, 19, "", "container free 19 GB)"),
        (60, 29, "30", "free memory below 30 GB"),
    ] {
        let (code, text) = acquire(host, container, floor);
        assert_eq!(code, Some(1), "{host} {container} {floor:?}: {text}");
        assert!(text.contains(said), "{said}: {text}");
    }
    for (host, container, floor) in [(20, 20, ""), (1, 1, "0")] {
        let (code, text) = acquire(host, container, floor);
        assert_eq!(code, Some(0), "{host} {container} {floor:?}: {text}");
        assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
        assert!(s.wait_free());
    }
}

/// ⟨TLS-89⟩ A `run`'s hold and timing are its command's too (owner decision
/// 2026-11-19: inherit): the run's own process killed outright while its
/// command lives leaves the slot held and timed, since that command still runs
/// (and still uses the memory); it frees the moment the command ends. A keeper
/// killed outright frees its hold at once, with no wait for anyone to notice.
///
/// Mutations (2026-11-19): `run` taking its hold in a keeper (`acquire ... 0`)
/// -> free while the orphaned command runs (red); `state` deciding from the
/// status file (`[[ -s $status_file ]]` for the lock probe) -> held after the
/// keeper's SIGKILL (red). Each restored, green.
#[test]
fn cdo_slot_a_hold_lives_exactly_as_long_as_its_processes() {
    let s = Slot::new();
    let mut run = s.bg(
        "A",
        &["run", "tools", "orphan", "--timed", "--", "sleep", "600"],
        &[],
    );
    let rpid = run.id() as i32;
    // The run's command (its `sleep 600`, which carries the slot folder in its
    // environment).
    let command = || -> Vec<i32> {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_string_lossy().parse::<i32>().ok())
            .filter(|p| {
                std::fs::read(format!("/proc/{p}/cmdline"))
                    .map(|c| c == b"sleep\x00600\x00")
                    .unwrap_or(false)
                    && std::fs::read(format!("/proc/{p}/environ"))
                        .map(|e| {
                            let want = format!("CDO_SLOT_DIR={}", s.dir().display());
                            e.split(|b| *b == 0).any(|v| v == want.as_bytes())
                        })
                        .unwrap_or(false)
            })
            .collect()
    };
    // Killed only once its command runs (TLS-89's 3x-under-load check: the
    // timing lock is taken before the build wait, so `timed=1` alone could
    // let the kill land before the command started, and nothing inherited).
    until("the run's command runs, timed", &|| {
        command().len() == 1 && s.probe() == "held=1 own=0 timed=1"
    });
    // SAFETY: SIGKILL to the run's bash only; its `sleep` lives on.
    unsafe { libc::kill(rpid, libc::SIGKILL) };
    run.0.wait().unwrap();
    for _ in 0..10 {
        assert_eq!(
            s.probe(),
            "held=1 own=0 timed=1",
            "the hold ended while its command ran"
        );
    }
    let kids = command();
    assert_eq!(kids.len(), 1, "precondition: the orphaned command lives");
    // SAFETY: SIGKILL to the orphaned `sleep` of this test's run.
    unsafe { libc::kill(kids[0], libc::SIGKILL) };
    until("the hold ended with its command", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });

    let (code, text) = s.run("A", &["acquire", "tools", "keeper"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let keeper = s.holder().expect("the status names the keeper");
    // SAFETY: SIGKILL to the keeper this test's acquire started.
    unsafe { libc::kill(keeper, libc::SIGKILL) };
    until("the keeper is gone", &|| {
        !std::path::Path::new(&format!("/proc/{keeper}")).exists()
            || std::fs::read_to_string(format!("/proc/{keeper}/stat"))
                .map(|t| t.contains(") Z "))
                .unwrap_or(true)
    });
    assert_eq!(
        s.run("B", &["status"], &[]),
        (Some(0), "free\n".into()),
        "a killed keeper's hold outlived it"
    );
}

/// The hook: while a timing runs (TLS-89), every session's builds, tests, gates
/// and CDO runs are refused (exit 2, naming the timing and the holder), the
/// holder's own included, in every shape a command line takes. While A holds
/// the slot untimed, B's gates and CDO runs are refused (naming the holder) and
/// B's builds and tests pass, as do all of A's. Reading a script, git and a
/// fixture `aldump` always pass; with the slot free everything passes; input it
/// cannot read passes (a hook bug must not stop every session).
///
/// TLS-89 mutations (2026-11-18): `BUILDS = False` dropped from the untimed
/// path -> B's `cargo test --test cli` refused under the untimed hold (red);
/// the timed branch dropped -> A's own `cargo test --test cli` passes under the
/// timing (red). Both restored, green.
///
/// Mutations: the wrapper skipping dropped -> `nice`, `timeout -k`, `taskset`
/// shapes pass; the first-word rule dropped (every word checked) -> `grep ...
/// scripts/cdo-gate` is refused; the quote-aware reading dropped (word by
/// word) -> commit messages and greps naming `cargo test` are refused; the
/// heredoc skip dropped -> a heredoc line `cargo test` is refused; the
/// information modes dropped -> `land --dry-run` is refused; the own-session
/// check dropped -> A is refused; TLS-61: `--dry-run` dropped from
/// `cdo-before-after`'s info arguments (its header since TLS-256) -> its
/// `--dry-run` is refused. TLS-200 (2026-12-03): `--speed-skip` dropped from
/// cdo-gate's -> it is refused under a timed hold (red).
/// TLS-89 review r7 (2026-11-19): the `cdo-slot` branch of `script_guarded`
/// dropped -> `scripts/cdo-slot run ... -- cargo build` passes the timing (red).
/// Review r8: `run`'s own words parsed as "the first `--`" again -> the
/// `'--'` reason hides the build (red); `cdo-slot` dropped from the PATH names
/// -> the bare `cdo-slot run ... -- cargo build` passes (red).
#[test]
fn cdo_slot_guard_refuses_other_sessions_while_held() {
    let s = Slot::new();
    let guarded = [
        "cargo test --test cli",
        "cd /work/x && nice -n 10 cargo +nightly build --release",
        "TREE_SITTER_AL_PATH=/x cargo clippy",
        "bash scripts/ci-steps task",
        "scripts/cdo-gate --only harness",
        "bash @REPO@/scripts/check-goldens",
        "timeout 60 cargo nextest run",
        "bash -c \"cargo check\"",
        "env FOO=1 setsid nohup cargo bench",
        "target/cdo/aldump --program-call-graph-stats /work/src/cdo-baseline/Cloud",
        "alsem analyze \"$CDO_WS\"",
        "bash scripts/land --push tools/x",
        "echo hi; cargo run --bin aldump",
        // Review r1 (Fable): aliases, cargo's flags, shell keywords, wrappers.
        "cargo t --test cli",
        "cargo -q test",
        "cargo --locked build",
        "if ! cargo build; then echo no; fi",
        "for t in r3 r4; do cargo test --test $t; done",
        "{ cargo test; } > log 2>&1",
        "RUSTFLAGS=\"-C a -C b\" cargo build",
        "timeout -k 5 600 cargo test",
        "nice -n10 cargo build",
        "taskset -c 0-5 cargo build",
        "/usr/bin/time -v target/release-fast/aldump --snapshot-memory /work/src/cdo-baseline/Cloud",
        "cd /work/src/cdo-baseline/Cloud && aldump --stats .",
        "python3 scripts/cdo-speed --warm HEAD",
        "cd scripts && ./cdo-gate /ws",
        "cargo \\\n  test",
        // Review r2 (Fable): option clusters, substitutions, `#` in words,
        // here-strings, process substitution, rustup/watch.
        "bash -lc \"cargo test\"",
        "out=\"$(cargo test 2>&1)\"",
        "x=`cargo test 2>&1`",
        "if [ $# -gt 0 ]; then cargo test; fi",
        "n=${#arr[@]}; cargo test",
        "jq . <<< x\ncargo test",
        "diff <(cargo test) expected",
        "rustup run nightly cargo test",
        "watch -n 5 cargo check",
        // Review r1 (sol): a quoted `#` is no comment; an unquoted heredoc's
        // body runs its substitutions; `'<<EOF'` in quotes starts no heredoc.
        "rg '# TODO' src && cargo test",
        "cat <<EOF\n$(cargo test)\nEOF",
        "echo '<<EOF'; cargo test",
        // Review r2 (sol): quoted operators are words; `$(...)` is matched
        // with its quotes; a whole heredoc delimiter; command-string wrappers.
        "echo '>' && cargo test",
        "out=\"$(printf ')'; cargo test)\"",
        "cat <<EOF-TEXT\ndoc\nEOF-TEXT\ncargo test",
        "watch -n 5 'cargo check'",
        "env -S 'cargo test'",
        // Review r3 (sol): information modes only where the script reads them;
        // shell options with operands before `-c`.
        "bash scripts/ci-steps build --dry-run",
        "bash scripts/ci-steps all --help",
        "bash -euo pipefail -c 'cargo test'",
        "bash -o pipefail -c 'cargo test 2>&1 | tee /tmp/t.log'",
        // TLS-61: a before/after run builds and measures.
        "scripts/cdo-before-after master",
        "python3 scripts/cdo-before-after --census master~1 master",
        // TLS-89: cargo naming the CDO workspace is a CDO run, timed or not.
        "cargo run --release --bin aldump -- --stats /work/src/cdo-baseline/Cloud",
        // Review r3 (sol): a python option's separate value is no script name.
        "python3 -X dev scripts/cdo-before-after master",
        // Review r4 (sol): clustered options ending in X take the next word.
        "python3 -IX dev scripts/cdo-before-after master",
        // Review r5 (sol): an attached value may itself end in W or X.
        "python3 -Wignore:W scripts/cdo-before-after master",
        // Review r7 (sol): the slot's own `run` wraps a command.
        "scripts/cdo-slot run lane rebuild -- cargo build",
        "bash /work/alsem/scripts/cdo-slot run lane r --timed -- timeout 60 cargo test",
        // Review r8 (sol): from PATH, and a reason that is itself `--`.
        "cdo-slot run lane x -- cargo build",
        "scripts/cdo-slot run lane '--' -- cargo build",
        // TLS-248: expansions. The line that passed a timing on 12-06, then a
        // variable the line assigns, one it does not, a substitution, an unknown
        // subcommand or script, and the shapes that already passed as builds.
        "bash $G/gate.sh && cd /w && E=\"env -u CDO_WS CARGO_BUILD_JOBS=6 timeout 1200\"; \
         ($E cargo test -p al-sem --lib x; $E cargo test --test cli y) > log 2>&1",
        "$E cargo test",
        "C=cargo; $C test",
        "\"$CARGO\" build",
        "${CARGO} build",
        "$(which cargo) test",
        "cargo $SUB",
        "for s in build test; do cargo $s; done",
        "bash $S",
        "(cargo test)",
        "env X=1 cargo test",
        "nice cargo build",
        // TLS-248: gates behind expansions it can read (refused untimed too).
        "S=scripts/cdo-gate; $S --only harness",
        "$E scripts/cdo-gate --only harness",
        // TLS-248 review r1 (sol, Fable): an assignment that may not run or is
        // overwritten, an expansion that may be no word, a quoted value, a `/`
        // inside the expansion, CDO behind a variable (refused untimed too).
        "A=cargo; false && A=echo; $A test",
        "S=scripts/ci-steps; (S=echo); $S all",
        "S=scripts/cdo-gate; (S=echo); $S --only harness",
        "E=echo; if true; then E=cargo; fi; $E build",
        "timeout $(true) 9 cargo test",
        "CMD=\"cargo test -p al-sem\"; bash -c \"$CMD\"",
        "$(echo /usr/bin/cargo) build",
        "bash ${S:-scripts/ci-steps} test",
        "\"$BIN\" --program-call-graph-stats /work/src/cdo-baseline/Cloud",
        // Fail closed by design: a program word it cannot read, under a timing.
        "E=git; $E status",
        // Review r2 (Fable): nested braces; CDO through `bash -c` (untimed too).
        "${CARGO:-${HOME}/.cargo/bin/cargo} build",
        "CMD=\"alsem analyze /work/src/cdo-baseline/Cloud\"; bash -c \"$CMD\"",
        // Review r3 (sol): `command` / `exec` options before the command.
        "C=cargo; command -p \"$C\" test",
        "C=cargo; exec -a cargo \"$C\" test",
        // Review r4 (sol): clustered options.
        "C=cargo; exec -la fake \"$C\" test",
        // Review r5 (sol): an attached name ending in `a`.
        "C=cargo; exec -adata \"$C\" test",
        // Review r4 (Fable): `$((` that is a subshell, not arithmetic; setsid / sudo options.
        "echo $((cargo test) | wc -l)",
        "echo \"$((cargo test) | wc -l)\"",
        "setsid -f cargo test",
        "C=cargo; sudo -n \"$C\" build",
        // Review r6 (sol): a cluster whose last letter takes a value.
        "sudo -nu root cargo test",
        // Review r7 (sol) and r6 (Fable).
        "env -S cargo test",
        "env -iS'cargo test'",
        "nohup -- cargo test",
        "taskset -ac 0-3 cargo test",
        // Review r9 / r10 (sol): option and syntax forms of the wrappers.
        "rustup run --install stable cargo test",
        "rustup -v run stable -- cargo test",
        "env -a fake cargo test",
        "stdbuf --output L cargo test",
        "eval -- 'cargo test'",
        "builtin -- exec cargo test",
        "coproc cargo test",
        "watch -q 2 cargo test",
        "source scripts/cdo-gate",
        "source -- scripts/cdo-gate",
        "env - scripts/cdo-gate",
        "bash --noprofile --rcfile scripts/cdo-gate -i",
        "python3 --check-hash-based-pycs always scripts/cdo-before-after master .",
        // TLS-251: commands that only exist after a shell step. A shell or python
        // reading stdin (a heredoc or here-string is read; a pipe fails closed).
        "printf '%s\\n' 'cargo test' | bash",
        "bash <<'EOF'\ncargo test\nEOF",
        "bash -s <<< 'cargo test'",
        "cat x | python3",
        "python3 - <<'EOF'\nimport os\nos.system('cargo build')\nEOF",
        // Brace expansion.
        "cargo {te,tes}st",
        "{scripts/ci-steps,all}",
        "{scripts/cdo-gate,--only} harness",
        // Cargo aliases and subcommands it does not know; xargs supplying one.
        "cargo --config 'alias.x=\"test\"' x",
        "cargo t2",
        "echo build | xargs cargo",
        // A CDO path built from a variable (refused untimed too).
        "W=/work/src; target/cdo/aldump --stats $W/cdo-baseline/Cloud",
        // Shell-language forms and python's `-c` code.
        "trap 'cargo test' EXIT",
        "repeat 1 cargo test",
        "BASH_ENV=scripts/cdo-gate bash -c :",
        "python3 -c 'import subprocess; subprocess.run([\"cargo\",\"test\"])'",
        "coproc NAME { cargo test; }",
        // Review r1 (Fable): two variables at once, a script read as stdin, other
        // process starts; other interpreters' code; relative paths and globs.
        "SRC=/work/src; NAME=cdo-baseline; alsem analyze $SRC/$NAME/Cloud",
        "A=/work/src/cdo; B=baseline/Cloud; alsem analyze $A-$B",
        "bash < scripts/cdo-gate",
        "python3 -c 'from os import system; system(\"cargo test\")'",
        "perl -le 'system q(cargo build)'",
        "node -e \"require('child_process').execSync('cargo test')\"",
        "cd /work/src && target/cdo/aldump --stats cdo-baseline/Cloud",
        "alsem analyze /work/src/cdo-*/Cloud",
        // Review r1 (sol): xargs's long options; a process API no list names
        // (under a timing any build named in code is refused, untimed only code
        // that starts a process counts, so these two pass an untimed hold);
        // values from different assignments mixed (refused untimed too).
        "printf test | xargs --max-procs 1 cargo",
        "ruby -e 'require \"open3\"; Open3.capture3(\"cargo\",\"test\")'",
        "python3 -c 'print(\"cargo test\")'",
        // TLS-256 r5: a repo script named in code counts beside a load or a
        // process start; only reading its text (`ast.parse(open(..).read())`)
        // runs nothing and passes.
        "python3 -c 'import runpy; runpy.run_path(\"scripts/cdo-speed\")'",
        "A=/work; false && A=/tmp; B=/tmp; B=src; alsem analyze $A/$B/cdo-baseline/Cloud",
        // Review r2 (sol): an fd-numbered redirect is not stdin; an option value
        // holding `e`; a shell started through a variable; more value
        // combinations than are tried (refused untimed too, but the ruby line).
        "sh <scripts/cdo-gate 9</dev/null",
        "ruby -ropen3 -e 'Open3.capture3(\"cargo\",\"test\")'",
        "S=bash; BASH_ENV=scripts/cdo-gate; $S -c :",
        "A=/tmp;A=/work;B=/bad;B=/src;C=/bad;C=/cdo;D=/bad;D=-baseline;E=/bad;E=/Cloud;\
         F=/bad;F=;G=/bad;G=;alsem analyze $A$B$C$D$E$F$G",
        // Review r3 (sol): any argument of perl/ruby/node/php is read as code; the
        // program behind `command -p` / `env -S`; `<>` and `<&` on stdin (the
        // `<>`, BASH_ENV rows refused untimed too).
        "php -n -r 'exec(\"cargo test\");'",
        "node --eval='require(\"child_process\").execSync(\"cargo test\")'",
        "perl -0x1e -e 'system q(cargo test)'",
        "BASH_ENV=scripts/cdo-gate command -p bash -c :",
        "BASH_ENV=scripts/cdo-gate env -S 'bash -c :'",
        "bash <> scripts/cdo-gate",
        "bash </dev/null <&3",
        // Review r4 (sol): perl/ruby/node/php code from stdin: a heredoc is read,
        // a pipe with no program argument fails closed.
        "node <<'EOF'\nrequire(\"child_process\").execSync(\"cargo test\")\nEOF",
        "echo 'system(\"cargo test\")' | perl",
        // Review r5 (sol): a heredoc is read whatever the options; a pipe fails
        // closed unless a script file is named.
        "ruby -r open3 <<'RUBY'\nOpen3.capture3(\"cargo\", \"test\")\nRUBY",
        "echo 'Open3.capture3(\"cargo\")' | ruby -r open3",
        // Review r6 (sol): an operand that looks like a file is no program.
        "perl -I ./lib <<'PERL'\nsystem \"cargo test\";\nPERL",
    ];
    // TLS-89: the guarded commands that are NOT only builds or tests (gates, CDO
    // runs): refused under an untimed hold too. Every other `guarded` entry is a
    // cargo build/test, ci-steps or check-goldens.
    // `bash $G/gate.sh ...` (a script path with a variable the line does not
    // give) is a command-line unknown: today's rule, a build here (Fable r1).
    let not_builds = [
        "scripts/cdo-gate --only harness",
        "target/cdo/aldump --program-call-graph-stats /work/src/cdo-baseline/Cloud",
        "alsem analyze \"$CDO_WS\"",
        "bash scripts/land --push tools/x",
        "/usr/bin/time -v target/release-fast/aldump --snapshot-memory /work/src/cdo-baseline/Cloud",
        "cd /work/src/cdo-baseline/Cloud && aldump --stats .",
        "python3 scripts/cdo-speed --warm HEAD",
        "cd scripts && ./cdo-gate /ws",
        "scripts/cdo-before-after master",
        "python3 scripts/cdo-before-after --census master~1 master",
        "cargo run --release --bin aldump -- --stats /work/src/cdo-baseline/Cloud",
        "python3 -X dev scripts/cdo-before-after master",
        "python3 -IX dev scripts/cdo-before-after master",
        "python3 -Wignore:W scripts/cdo-before-after master",
        "S=scripts/cdo-gate; $S --only harness",
        "$E scripts/cdo-gate --only harness",
        "S=scripts/cdo-gate; (S=echo); $S --only harness",
        "\"$BIN\" --program-call-graph-stats /work/src/cdo-baseline/Cloud",
        "CMD=\"alsem analyze /work/src/cdo-baseline/Cloud\"; bash -c \"$CMD\"",
        "source scripts/cdo-gate",
        "source -- scripts/cdo-gate",
        "env - scripts/cdo-gate",
        "bash --noprofile --rcfile scripts/cdo-gate -i",
        "python3 --check-hash-based-pycs always scripts/cdo-before-after master .",
        "{scripts/cdo-gate,--only} harness",
        "W=/work/src; target/cdo/aldump --stats $W/cdo-baseline/Cloud",
        "BASH_ENV=scripts/cdo-gate bash -c :",
        "SRC=/work/src; NAME=cdo-baseline; alsem analyze $SRC/$NAME/Cloud",
        "A=/work/src/cdo; B=baseline/Cloud; alsem analyze $A-$B",
        "bash < scripts/cdo-gate",
        "cd /work/src && target/cdo/aldump --stats cdo-baseline/Cloud",
        "alsem analyze /work/src/cdo-*/Cloud",
        "A=/work; false && A=/tmp; B=/tmp; B=src; alsem analyze $A/$B/cdo-baseline/Cloud",
        "sh <scripts/cdo-gate 9</dev/null",
        "S=bash; BASH_ENV=scripts/cdo-gate; $S -c :",
        "A=/tmp;A=/work;B=/bad;B=/src;C=/bad;C=/cdo;D=/bad;D=-baseline;E=/bad;E=/Cloud;\
         F=/bad;F=;G=/bad;G=;alsem analyze $A$B$C$D$E$F$G",
        "BASH_ENV=scripts/cdo-gate command -p bash -c :",
        "BASH_ENV=scripts/cdo-gate env -S 'bash -c :'",
        "bash <> scripts/cdo-gate",
    ];
    assert!(not_builds.iter().all(|c| guarded.contains(c)));
    let free = [
        "grep -n x scripts/cdo-gate",
        "cat scripts/land",
        "git status",
        "target/cdo/aldump --stats tests/r0-corpus/x",
        "echo cargo test",
        "cargo --version",
        "ls target",
        // Review r1 (Fable): text that names a build is not a build.
        "git commit -m \"fix: slot; cargo test green\"",
        "git commit -m \"$(cat <<'EOF'\nfix\n\ncargo test --test cli\nEOF\n)\"",
        "rg \"(cargo build|cargo test)\" docs",
        "echo \"(scripts/cdo-gate --only x)\"",
        "scripts/land --dry-run tools/x",
        "scripts/cdo-gate --layout",
        // TLS-200: the speed-skip decision alone (git only).
        "scripts/cdo-gate --speed-skip",
        "bash scripts/ci-steps fmt",
        "# cargo test later",
        "cat > notes.md <<'EOF'\ncargo test --test cli\nEOF",
        // Review r1 (sol): single quotes and a quoted heredoc run nothing.
        "git commit -m 'document $(cargo test)'",
        "printf '%s\\n' '$(cargo test)'",
        "cat <<'EOF'\n$(cargo test)\nEOF",
        // Review r2 (sol): a quoted `;` is a word; a commit message with an
        // apostrophe and parentheses in a heredoc inside `$(...)`.
        "printf '%s\\n' ';' cargo test",
        // Review r4 (sol): cdo-speed's argparse help builds nothing.
        "scripts/cdo-speed --help",
        "python3 scripts/cdo-speed --help",
        // Fable r3: a syntax check runs nothing.
        "bash -n scripts/land && bash -n scripts/cdo-gate",
        // TLS-61: its --dry-run and --help, wherever given, run nothing.
        "scripts/cdo-before-after master --dry-run",
        "python3 scripts/cdo-before-after --help",
        "git commit -m \"$(cat <<'EOF'\nfix: don't (really) run cargo test\n\nCo-Authored-By: x\nEOF\n)\"",
        // Review r7 (sol): the slot itself, and its `run` of a harmless command.
        "scripts/cdo-slot status",
        "bash scripts/cdo-slot run lane x -- git status",
        "scripts/cdo-slot run lane '--' --timeout 5 -- git status",
        // TLS-248 (orchestrator): read-only commands with a plain program word
        // pass a timing, and so do a timed run's own drivers.
        "jq -c '.state' /coord/tasks/TLS-248/runs/002/claim.json",
        "git log --oneline -3",
        "grep -rn cargo scripts/",
        "kraken coord status",
        // TLS-256: a timed run's own driver, read and found harmless.
        "scripts/cdo-slot run tools tls233 --timed -- python3 @T@/driver.py --block C",
        "bash scripts/cdo-slot run tools t --timed -- timeout 4800 python3 @T@/driver.py",
        // TLS-248: expansions that are not a command name.
        "X=$(git rev-parse HEAD); echo $X",
        "cat $LOG",
        // Review r2 (Fable): a scratch script given a gate script's path.
        "bash @T@/driver.sh scripts/cdo-gate",
        "python3 -B @REPO@/scripts/gate-env scripts/land",
        // Review r3 (Fable): arithmetic is part of a word; sol: `command -v` prints.
        "tail -n +$((n+1)) \"$LOG\"",
        "echo $(( $(wc -l < f) + 1 ))",
        "command -v cargo",
        // Review r4 (sol): bash refuses an invalid option and runs nothing.
        "command -x cargo test",
        "\"$CLAUDE_PROJECT_DIR\"/scripts/cdo-slot status",
        "echo \"$E cargo test\"",
        // TLS-251: what a shell or python reads is read; braces only expand
        // unquoted; cargo's own non-building subcommands; printing modes.
        "bash <<'EOF'\ngit status\nEOF",
        "python3 -c 'import json; print(1)'",
        "python3 - <<'EOF'\nimport subprocess\nsubprocess.run(['git','log'])\nEOF",
        "python3 --version",
        "bash --version",
        "echo {a,b}",
        "jq '{a,b}' x.json",
        "find . -exec ls {} \\;",
        "echo ${x,,}",
        "cargo fmt --check",
        "cargo metadata --format-version 1",
        "trap - EXIT",
        "W=/work/src; ls $W",
        "jq . <<< '{\"a\":1}'",
        // Review r1 (Fable): `--explain` takes a value; code that starts no
        // process; a lone wildcard or a look-alike path is not the workspace.
        "cargo --explain E0308",
        "node -e 'console.log(1)'",
        "perl -ne 'print' x.txt",
        "target/cdo/aldump --stats *",
        "alsem analyze /tmp/cdo-baseline-copy/Cloud",
        // Review r1 (sol): BASH_ENV/ENV with no shell started; the last stdin
        // redirect wins.
        "ENV=scripts/cdo-gate git status",
        "sh <scripts/cdo-gate </dev/null",
        // Review r2 (sol): a shell name as data starts no shell; a heredoc on
        // fd 3 is not what bash reads.
        "BASH_ENV=scripts/cdo-gate echo bash",
        "bash 3<<'EOF' <<'X'\ncargo test\nEOF\ngit status\nX",
        // Review r3 (sol): interpreter code that names nothing guarded; `command -v`.
        "node -e 'console.log(process.version)'",
        "ruby -ropen3 -e 'puts 1'",
        "BASH_ENV=scripts/cdo-gate command -v bash",
        // Review r4 (sol): an interpreter's stdin that runs nothing guarded, a
        // script with an input file, a printing mode.
        "node <<'EOF'\nconsole.log(1)\nEOF",
        "node @T@/driver.js < input.txt",
        "node --version",
        // Review r5 (sol): inline code with no stdin.
        "node -e 'console.log(1)'",
    ];
    // TLS-256: script files the guard cannot read (a path with an expansion, a
    // missing file): unknown, refused under a timing and under another session's
    // untimed hold (Q1), never with the slot free or under the session's own hold.
    let from_files = [
        "python3 \"$SCRATCH/probe.py\"",
        "bash \"$S/probe.sh\" scripts/cdo-gate",
        "python3 -B \"$W\"/scripts/gate-env scripts/land",
        "$HOME/tls256-no-such-dir/tool --list",
        "node script.js < input.txt",
    ];
    std::fs::write(s.0.path().join("driver.py"), "print('measuring')\n").unwrap();
    std::fs::write(s.0.path().join("driver.sh"), "echo \"$1\"\n").unwrap();
    std::fs::write(s.0.path().join("driver.js"), "console.log(1)\n").unwrap();
    for (c, (code, text)) in from_files.iter().zip(guard_many(&s, "B", &from_files)) {
        assert_eq!(code, Some(0), "slot free: {c}: {text}");
    }
    // The hook's calls run 8 at a time (`guard_many`): one after another, the
    // ~400 calls passed the 300 s watchdog under a landing's load (TLS-102).
    let both: Vec<&str> = guarded.iter().chain(&free).copied().collect();
    for (c, (code, text)) in both.iter().zip(guard_many(&s, "B", &both)) {
        assert_eq!(code, Some(0), "slot free: {c}: {text}");
    }
    // Timed (bound to a stand-in timing process; no build name can match).
    let mut timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &[
            "acquire",
            "orchestrator",
            "speed tls89",
            "--bind",
            &tpid,
            "--timed",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    for who in ["A", "B"] {
        for (c, (code, text)) in guarded.iter().zip(guard_many(&s, who, &guarded)) {
            assert_eq!(code, Some(2), "timed, {who}: {c}: {text}");
            assert!(
                text.contains("timed by orchestrator since")
                    && text.contains("(speed tls89)")
                    && text.contains("Not run:"),
                "{c}: {text}"
            );
        }
    }
    for (c, (code, text)) in free.iter().zip(guard_many(&s, "B", &free)) {
        assert_eq!(code, Some(0), "timed: {c}: {text}");
    }
    for who in ["A", "B"] {
        for (c, (code, text)) in from_files.iter().zip(guard_many(&s, who, &from_files)) {
            assert_eq!(
                code,
                Some(2),
                "timed, {who}, a file it cannot read: {c}: {text}"
            );
        }
    }
    // TLS-248: a refusal of a name it cannot read says so.
    let (code, text) = s.guard("B", "\"$CARGO\" build");
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("variable or command substitution the guard cannot read"),
        "{text}"
    );
    // TLS-268: `cargo {te,tes}st` is refused as the build `cargo test tesst`
    // (brace expansion ran), not as the unknown subcommand `{te,tes}st`, which
    // a timing refuses too.
    // The log line read is this call's own: every earlier call has returned.
    let log_path = s.dir().join("guard-refusals.log");
    let before = std::fs::read_to_string(&log_path).unwrap_or_default();
    let (code, text) = s.guard("B", "cargo {te,tes}st");
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("Not run:") && !text.contains("does not know"),
        "{text}"
    );
    let log = std::fs::read_to_string(&log_path).unwrap();
    let new = log
        .strip_prefix(before.as_str())
        .expect("the log only grows");
    assert_eq!(new.lines().count(), 1, "{new}");
    assert!(new.contains(" hazard=build "), "{new}");
    timing.kill().unwrap();
    timing.wait().unwrap();
    assert!(s.wait_free());

    // Untimed: only another session's gates and CDO runs.
    let (code, text) = s.run("A", &["acquire", "orchestrator", "landing tls60"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let (from_b, from_a) = (guard_many(&s, "B", &guarded), guard_many(&s, "A", &guarded));
    for ((c, (code, text)), (a_code, a_text)) in guarded.iter().zip(from_b).zip(from_a) {
        if not_builds.contains(c) {
            assert_eq!(code, Some(2), "{c}: {text}");
            assert!(
                text.contains("held by orchestrator (landing tls60)"),
                "{c}: {text}"
            );
        } else {
            assert_eq!(code, Some(0), "a build beside an untimed hold: {c}: {text}");
        }
        assert_eq!(a_code, Some(0), "the holder's own: {c}: {a_text}");
    }
    for (c, (code, text)) in free.iter().zip(guard_many(&s, "B", &free)) {
        assert_eq!(code, Some(0), "{c}: {text}");
    }
    let (from_b, from_a) = (
        guard_many(&s, "B", &from_files),
        guard_many(&s, "A", &from_files),
    );
    for (k, ((c, (code, text)), (a_code, a_text))) in
        from_files.iter().zip(from_b).zip(from_a).enumerate()
    {
        // The first three: a script path the LINE makes with a variable it does
        // not give, a command-line unknown, keeps today's rule (Fable r1); the
        // others: a missing file (Q1).
        let want = if k < 3 { 0 } else { 2 };
        assert_eq!(code, Some(want), "untimed: {c}: {text}");
        assert_eq!(a_code, Some(0), "the holder's own: {c}: {a_text}");
    }
    // Fail closed (review r1, both): input it cannot read or no session id, under
    // another's untimed hold: refused for what counts there, as for B.
    let (code, text) = s.guard_raw("not json");
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("internal error"), "{text}");
    let other_tool = r#"{"tool_name":"Read","session_id":"B","tool_input":{"file_path":"x"}}"#;
    assert_eq!(s.guard_raw(other_tool).0, Some(0));
    let no_session = |c: &str| {
        serde_json::json!({"tool_name": "Bash", "tool_input": {"command": c}}).to_string()
    };
    assert_eq!(s.guard_raw(&no_session("cargo test")).0, Some(0), "a build");
    let (code, text) = s.guard_raw(&no_session("scripts/cdo-gate"));
    assert_eq!(code, Some(2), "no session id is no holder: {text}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert_eq!(s.guard_raw("not json").0, Some(0), "free: allowed");

    // A's own BOUND hold (its land or cdo-gate): A's commands still pass, B's
    // do not (review r2: only another session's hold stops a session).
    // Mutation: the hook's own-session check limited to unbound holds -> A
    // is refused here.
    let mut land = sleeper();
    let pid = land.id().to_string();
    let (code, text) = s.run("A", &["acquire", "land", "landing x", "--bind", &pid], &[]);
    assert_eq!(code, Some(0), "{text}");
    let a = s.guard("A", "scripts/cdo-gate --only harness");
    let b = s.guard("B", "scripts/cdo-gate --only harness");
    land.kill().unwrap();
    land.wait().unwrap();
    assert_eq!(a.0, Some(0), "A under its own bound hold: {}", a.1);
    assert_eq!(b.0, Some(2), "B: {}", b.1);
    assert!(s.wait_free());
}

/// What a command line's scripts do, for [`cdo_slot_guard_reads_scripts`].
#[derive(Clone, Copy, PartialEq, Debug)]
enum Does {
    Build,
    Cdo,
    /// A file the guard cannot read or judge (Q1: counts under another
    /// session's untimed hold too).
    Unknown,
    Nothing,
}

/// The `bin/activate` python 3.14's `venv` writes, its folder as `@VENV@`.
const STOCK_ACTIVATE: &str = r#"# This file must be used with "source bin/activate" *from bash*
# You cannot run it directly

deactivate () {
    # reset old environment variables
    if [ -n "${_OLD_VIRTUAL_PATH:-}" ] ; then
        PATH="${_OLD_VIRTUAL_PATH:-}"
        export PATH
        unset _OLD_VIRTUAL_PATH
    fi
    if [ -n "${_OLD_VIRTUAL_PYTHONHOME:-}" ] ; then
        PYTHONHOME="${_OLD_VIRTUAL_PYTHONHOME:-}"
        export PYTHONHOME
        unset _OLD_VIRTUAL_PYTHONHOME
    fi

    # Call hash to forget past locations. Without forgetting
    # past locations the $PATH changes we made may not be respected.
    # See "man bash" for more details. hash is usually a builtin of your shell
    hash -r 2> /dev/null

    if [ -n "${_OLD_VIRTUAL_PS1:-}" ] ; then
        PS1="${_OLD_VIRTUAL_PS1:-}"
        export PS1
        unset _OLD_VIRTUAL_PS1
    fi

    unset VIRTUAL_ENV
    unset VIRTUAL_ENV_PROMPT
    if [ ! "${1:-}" = "nondestructive" ] ; then
    # Self destruct!
        unset -f deactivate
    fi
}

# unset irrelevant variables
deactivate nondestructive

# on Windows, a path can contain colons and backslashes and has to be converted:
case "$(uname)" in
    CYGWIN*|MSYS*|MINGW*)
        # transform D:\path\to\venv to /d/path/to/venv on MSYS and MINGW
        # and to /cygdrive/d/path/to/venv on Cygwin
        VIRTUAL_ENV=$(cygpath @VENV@)
        export VIRTUAL_ENV
        ;;
    *)
        # use the path as-is
        export VIRTUAL_ENV=@VENV@
        ;;
esac

_OLD_VIRTUAL_PATH="$PATH"
PATH="$VIRTUAL_ENV/"bin":$PATH"
export PATH

VIRTUAL_ENV_PROMPT=venv
export VIRTUAL_ENV_PROMPT

# unset PYTHONHOME if set
# this will fail if PYTHONHOME is set to the empty string (which is bad anyway)
# could use `if (set -u; : $PYTHONHOME) ;` in bash
if [ -n "${PYTHONHOME:-}" ] ; then
    _OLD_VIRTUAL_PYTHONHOME="${PYTHONHOME:-}"
    unset PYTHONHOME
fi

if [ -z "${VIRTUAL_ENV_DISABLE_PROMPT:-}" ] ; then
    _OLD_VIRTUAL_PS1="${PS1:-}"
    PS1="("venv") ${PS1:-}"
    export PS1
fi

# Call hash to forget past commands. Without forgetting
# past commands the $PATH changes we made may not be respected
hash -r 2> /dev/null
"#;

/// The scratch scripts of [`cdo_slot_guard_reads_scripts`], in `t`.
fn script_fixtures(t: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let write = |name: &str, text: &str, exec: bool| {
        let p = t.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        let mode = if exec { 0o755 } else { 0o644 };
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let td = t.display();
    write("build.sh", "cargo build\n", false);
    write("x", "#!/bin/bash\ncargo test\n", true);
    write("y", "cargo test\n", true);
    write(
        "b.py",
        "import subprocess\nsubprocess.run([\"cargo\", \"build\"])\n",
        false,
    );
    write("say.py", "print('cargo build is not run here')\n", false);
    // Review r1: real drivers' shapes. Harmless: a `#!`, a docstring with prose
    // after "source" and "python3", a process start of git, cargo in a print.
    write(
        "drv.py",
        "#!/usr/bin/env python3\n\"\"\"Count the rows of each source file; python3 is the type.\"\"\"\n\
         import subprocess, sys\n# walk every node; system fields are skipped\n\
         head = subprocess.run([\"git\", \"rev-parse\", \"HEAD\"], capture_output=True).stdout\n\
         print(\"cargo build\", file=sys.stderr)\n",
        false,
    );
    write("bd", "#!/bin/bash\ncargo build\n", true);
    write(
        "helper.py",
        &format!("import subprocess\nsubprocess.run([\"{td}/bd\"], check=True)\n"),
        false,
    );
    write(
        "exe.py",
        "import subprocess, sys\nsubprocess.run([sys.executable, \"b.py\"], check=True)\n",
        false,
    );
    write(
        "join.py",
        "import os, subprocess\nROOT = os.environ[\"ROOT\"]\n\
         subprocess.run([os.path.join(ROOT, \"scripts\", \"check-goldens\")], check=True)\n",
        false,
    );
    write(
        "args.py",
        "import subprocess, sys\nsubprocess.run(sys.argv[1:], check=True)\n",
        false,
    );
    write(
        "args-cargo.py",
        "import subprocess, sys\nCARGO = \"cargo\"\nsubprocess.run([sys.argv[1]], check=True)\n",
        false,
    );
    write("pbin/drv", "#!/bin/bash\necho hi\n", true);
    write("build-env", "cargo build\n", false);
    write("ok.ps1", "echo hi\n", false);
    // A NUL past the first 4 KiB, in a script name (it crashed os.stat: Fable r1).
    write(
        "nul.sh",
        &format!("{}bash x\0y\n", "echo hi\n".repeat(600)),
        false,
    );
    write("cd.sh", &format!("cd {td}/d2\n"), false);
    // Review r2, the union rule: a build here, harmless in safe/ (and build/run.py
    // a build, ./run.py harmless), so a reading of only one folder fails a row.
    write("risky.sh", "cargo build\n", false);
    write("safe/risky.sh", "echo hi\n", false);
    write("safe/build-env", "echo hi\n", false);
    write("run.py", "print(1)\n", false);
    write(
        "build/run.py",
        "import subprocess\nsubprocess.run([\"cargo\", \"build\"])\n",
        false,
    );
    // Review r2, code (Fable's and sol's repros).
    write(
        "alias.py",
        "import subprocess as sp\nsp.run([\"cargo\", \"build\"], check=True)\n",
        false,
    );
    write(
        "alias3.py",
        "from subprocess import run as go\ngo([\"cargo\", \"test\"])\n",
        false,
    );
    write(
        "append.py",
        "import subprocess\ncmd = [\"git\"]\ncmd.append(\"build\")\nsubprocess.run(cmd)\nCARGO = \"cargo\"\n",
        false,
    );
    write(
        "comment.py",
        "\"\"\"Example:\n    subprocess.run(['cargo', 'build'])\n\"\"\"\nimport subprocess\n\
         # old way: subprocess.run([\"cargo\", \"build\"])\nprint(subprocess.run([\"git\", \"status\"]))\n",
        false,
    );
    write(
        "doc-real.py",
        "\"\"\"Builds.\"\"\"\nimport subprocess\nsubprocess.run([\"cargo\", \"build\"])  # a real call\n",
        false,
    );
    write(
        "sh.py",
        "import subprocess\ndef sh(cmd):\n    subprocess.run(cmd, shell=True, check=True)\nsh(\"cd x && cargo test\")\n",
        false,
    );
    write(
        "r25.py",
        "import subprocess, sys\nexe = sys.argv[1]\nWS = \"/work/src/cdo-baseline/Cloud\"\n\
         subprocess.Popen([exe, \"mcp\", \"--workspace\", WS])\n",
        false,
    );
    write(
        "mcp.py",
        "import argparse, subprocess\np = argparse.ArgumentParser()\np.add_argument(\"--alsem\")\n\
         p.add_argument(\"--ws\")\na = p.parse_args()\nsubprocess.Popen([a.alsem, \"mcp\", \"--workspace\", a.ws])\n",
        false,
    );
    write(
        "word.py",
        "import subprocess, sys\nCARGO = \"cargo\"\nsubprocess.run([\"git\", sys.argv[1]])\n",
        false,
    );
    write("imp.py", "import b\n", false);
    // Review r3 (Fable's and sol's repros): line-wide unions, code calls.
    write("safe/cdo.sh", "echo hi\n", false);
    write("drv-run.sh", "python3 run.py\n", false);
    write(
        "str.py",
        "print(\"subprocess.run(['cargo', 'build'])\")\n",
        false,
    );
    write(
        "kwargs.py",
        "import subprocess\nsubprocess.run(args=[\"cargo\", \"build\"], check=True)\n",
        false,
    );
    write(
        "al2.py",
        "import subprocess as run\nrun.run([\"bash\", \"risky.sh\"])\n",
        false,
    );
    write(
        "bound.py",
        "import subprocess\nr = subprocess.run\nr([\"cargo\", \"build\"])\n",
        false,
    );
    write(
        "multi.py",
        "import os, subprocess as sp\nsp.run([\"cargo\", \"build\"])\n",
        false,
    );
    write(
        "fromp.py",
        "from subprocess import (\n    run as go,\n)\ngo([\"cargo\", \"build\"])\n",
        false,
    );
    write(
        "chdir.py",
        &format!(
            "import os, subprocess, sys\nos.chdir(\"{td}/build\")\nsubprocess.run([sys.executable, \"run.py\"])\n"
        ),
        false,
    );
    write(
        "chdir2.py",
        "import os\nos.chdir(os.environ[\"X\"])\nos.system(\"bash run.sh\")\n",
        false,
    );
    write(
        "kwcwd.py",
        "import subprocess\nopts = dict(cwd=\"d1\")\nsubprocess.run([\"bash\", \"run.sh\"], **opts)\n",
        false,
    );
    write(
        "shcwd.py",
        &format!(
            "import subprocess\nsubprocess.run(\"python3 run.py\", shell=True, cwd=\"{td}/build\")\n"
        ),
        false,
    );
    write(
        "tri.py",
        "import subprocess\nsubprocess.run(\n    \"\"\"\n    set -e\n    cargo build\n    \"\"\", shell=True)\n",
        false,
    );
    write(
        "tri2.py",
        "import subprocess\nSCRIPT = (\n    \"\"\"cargo build --release\"\"\"\n)\nsubprocess.run(SCRIPT, shell=True)\n",
        false,
    );
    write("cyc1.py", "import cyc2\n", false);
    write(
        "cyc2.py",
        "import cyc1\nimport subprocess\nsubprocess.run([\"cargo\", \"build\"])\n",
        false,
    );
    write("pkgimp.py", "from pkg import mod\n", false);
    write("pkg/__init__.py", "", false);
    write(
        "pkg/mod.py",
        "import subprocess\nsubprocess.run([\"cargo\", \"build\"])\n",
        false,
    );
    write(
        "n1.js",
        &format!(
            "const {{spawn}} = require(\"child_process\");\nspawn(\"python3\", [\"run.py\"], {{cwd: \"{td}/build\"}});\n"
        ),
        false,
    );
    // Review r4: a driver of a relative script; a sourced file's value and `cd`;
    // two PATH folders holding one name; code whose folder, program or helper
    // parameter the guard cannot read as a literal.
    write("drv2.sh", "bash run.sh\n", false);
    // Absolute folders (TLS-270: a relative one is unknown from the folders it
    // does not exist from).
    write("setd.sh", &format!("D={td}/d2\n"), false);
    write("srcdrv.sh", "source cd.sh\nbash run.sh\n", false);
    write("psafe/pdrv", "#!/bin/bash\necho hi\n", true);
    write("pbuild/pdrv", "#!/bin/bash\ncargo build\n", true);
    write("lbd", "#!/bin/bash\ncargo build\n", true);
    write(
        "retry.py",
        "import subprocess, sys\nsubprocess.run(sys.argv[1:])\n",
        false,
    );
    write(
        "fcwd.py",
        "import subprocess\nwt = \".\"\nsubprocess.run([\"bash\", \"run.sh\"], cwd=f\"{wt}/d2\")\n",
        false,
    );
    write(
        "pluscwd.py",
        "import subprocess\nROOT = \".\"\nsubprocess.run([\"bash\", \"run.sh\"], cwd=ROOT + \"/d2\")\n",
        false,
    );
    write(
        "shadow4.py",
        "import subprocess, sys\ndef sh(args):\n    subprocess.check_call(args)\nargs = [\"git\", \"status\"]\n\
         sh(args)\nsh([\"cargo\", \"test\"] + sys.argv[1:])\n",
        false,
    );
    // Review r5: a venv's activate (a PATH the guard cannot read); a sourced file
    // that names the workspace.
    // Its two lines that matter: a value the guard cannot read, then PATH from it;
    // and the stock file's `case` (its patterns are no commands).
    write(
        "venv/bin/activate",
        &format!(
            "VIRTUAL_ENV=$(realpath {td}/venv)\ncase \"$(uname)\" in\n    Linux*)\n        export X=1\n        ;;\nesac\n\
             PATH=\"$VIRTUAL_ENV/\"bin\":$PATH\"\nexport PATH\n"
        ),
        false,
    );
    // The stock python 3.14 `activate`, unmodified but for its folder (review r6):
    // its PATH values give more than 16 orders, it calls its own `deactivate`, and
    // its Windows branch runs `cygpath`, which no PATH finds here (the carded false
    // refusal: a name exemption let `PATH="$(cat f):$PATH" cygpath` pass, sol r6).
    write(
        "venv2/bin/activate",
        &STOCK_ACTIVATE.replace("@VENV@", &format!("{td}/venv2")),
        false,
    );
    // The same file with `cygpath` made `realpath` (installed): the 16-order fallback
    // and the `deactivate` function rule are what make it pass (P140, P141).
    write(
        "venv3/bin/activate",
        &STOCK_ACTIVATE
            .replace("@VENV@", &format!("{td}/venv3"))
            .replace("cygpath", "realpath"),
        false,
    );
    // Review r6: a file run twice; one that leaves a job behind; copy sources; an
    // inherited script path; a source inside a sourced file; a copied alsem.
    write("twice.sh", "bash run.sh\ncp build.sh run.sh\n", false);
    write("bgdrv.sh", "(sleep 3; bash run.sh) &\n", false);
    write("src.sh", "echo hi\n", false);
    write("old.sh", "echo hi\n", false);
    write(
        "inh.sh",
        &format!("false && P={td}/run.sh; bash \"$P\"\n"),
        false,
    );
    write(
        "souter.sh",
        "source ./ws.env; alsem analyze \"$WS\"\n",
        false,
    );
    write("d3/alsem", "\u{7f}ELF\0binary", true);
    write("ws.env", "WS=/work/src/cdo-baseline/Cloud\n", false);
    write(
        "pipe.pl",
        "open(my $fh, \"cargo test 2>&1 |\") or die;\n",
        false,
    );
    write("sys.rb", "system \"cargo\", \"build\"\n", false);
    write(
        "cdo.sh",
        "alsem analyze /work/src/cdo-baseline/Cloud\n",
        false,
    );
    write("outer.sh", &format!("bash {td}/build.sh\n"), false);
    write(
        "looped.sh",
        &format!("for i in 1 2; do bash {td}/build.sh; done\n"),
        false,
    );
    write("loop1", &format!("bash {td}/loop2\n"), false);
    write("loop2", &format!("bash {td}/loop1\necho hi\n"), false);
    write("d1/run.sh", "bash ./w.sh\n", false);
    write("d1/w.sh", "echo hi\n", false);
    write("d2/w.sh", "cargo build\n", false);
    // TLS-262: a folder literally named `$HOME` (`S='$HOME'; PATH="${S:-x}:$PATH"`).
    write("$HOME/slotprobe262", "#!/bin/bash\ncargo build\n", true);
    // TLS-270: folders a line nests into. n1/x.sh builds, x.sh is harmless (what
    // `../x.sh` from n1 reads; from n1/n1 it is n1/x.sh); fa/, fb/ and ga/gb/
    // exist, fa/fb/ and gb/ do not.
    write("n1/x.sh", "cargo build\n", false);
    write("x.sh", "echo hi\n", false);
    for d in ["fa", "fb", "ga/gb"] {
        std::fs::create_dir_all(t.join(d)).unwrap();
    }
    // Review r1 (Fable): ga/only.sh builds (`cd ga/gb && cd ..` reaches it).
    write("ga/only.sh", "cargo build\n", false);
    // TLS-274: what a line reaches through an unknown folder. bin/tool is harmless,
    // n1/bin/tool builds (a relative PATH folder from n1); n1/mod274.py builds and
    // no mod274.py is in fx; n1/c274.sh runs alsem on CDO, c274.sh is harmless;
    // m1/run.sh is harmless and m1/m1/run.sh builds; lk links to far/inner, whose
    // physical parent far/ holds a run.sh that builds.
    write("bin/tool", "#!/bin/bash\necho hi\n", true);
    write("n1/bin/tool", "#!/bin/bash\ncargo build\n", true);
    write(
        "n1/mod274.py",
        "import subprocess\nsubprocess.run([\"cargo\", \"build\"])\n",
        false,
    );
    write("imp274.py", "import mod274\n", false);
    write("pathdrv.sh", "PATH=bin:$PATH\ntool\n", false);
    write(
        "n1/c274.sh",
        "alsem analyze /work/src/cdo-baseline/Cloud\n",
        false,
    );
    write("c274.sh", "echo hi\n", false);
    write("m1/run.sh", "echo hi\n", false);
    write("m1/m1/run.sh", "cargo build\n", false);
    write("far/run.sh", "cargo build\n", false);
    // TLS-276: dc/ holds CDO runs (a PATH tool and a script) no other folder has.
    write(
        "dc/bin/tool",
        "#!/bin/bash\nalsem analyze /work/src/cdo-baseline/Cloud\n",
        true,
    );
    write(
        "dc/c276.sh",
        "alsem analyze /work/src/cdo-baseline/Cloud\n",
        false,
    );
    std::fs::create_dir_all(t.join("far/inner")).unwrap();
    std::os::unix::fs::symlink(t.join("far/inner"), t.join("lk")).unwrap();
    // Harmless where a rule is what makes the row unknown (the proof can fail).
    write("run.sh", "echo hi\n", false);
    write("new.sh", "echo hi\n", false);
    // Five files deep: past the limit of 4.
    for i in 1..5 {
        write(
            &format!("c{i}.sh"),
            &format!("bash {td}/c{}.sh\n", i + 1),
            false,
        );
    }
    write("c5.sh", "echo hi\n", false);
    // The same file (one inode) in two folders: the memo keys on the folder.
    std::fs::hard_link(t.join("d1/run.sh"), t.join("d2/run.sh")).unwrap();
    write("bunny", "#!/usr/bin/env bun\nconsole.log(1)\n", true);
    let test = "[[ -n x && cargo == y ]] && echo\n";
    write("dbl", &format!("#!/bin/bash\n{test}"), true);
    write("dashy", &format!("#!/bin/dash\n{test}"), true);
    write("noshebang", test, true);
    write("big.sh", &"echo hi\n".repeat(80 * 1024), false);
    write("locked.sh", "echo hi\n", false);
    std::fs::set_permissions(t.join("locked.sh"), std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::create_dir_all(t.join("dir.sh")).unwrap();
    std::os::unix::fs::symlink(t.join("build.sh"), t.join("link.sh")).unwrap();
    // ⟨TLS-344⟩ A link into the guard's own repository ([`checkout`]): a repo script.
    std::os::unix::fs::symlink(checkout().join("scripts/check-goldens"), t.join("cg-link"))
        .unwrap();
}

/// ⟨TLS-256⟩ The guard reads the scripts a command runs (D3-D5): a scratch
/// script that builds or runs alsem on CDO is judged by its text, one it cannot
/// read is `unknown` (Q1), and the matrix (D1) holds per state: free and the
/// session's own untimed hold refuse nothing; another session's untimed hold
/// refuses CDO and unknown; a timing refuses build, CDO and unknown, the timing
/// holder's own included.
#[test]
fn cdo_slot_guard_reads_scripts() {
    // Named, not `*`: a glob import hides the env-var consts from regen_atomic_writes' scan.
    use Does::{Build, Cdo, Nothing, Unknown};
    // Under /tmp: the PATH= rows name its folder, which must not name the
    // workspace or hold a word the guard reads (Fable r1).
    let s = Slot::new_in(std::path::Path::new("/tmp"));
    let t = s.0.path().join("fx");
    script_fixtures(&t);
    let rows: &[(&str, Does)] = &[
        ("bash build.sh", Build),
        ("./x", Build),
        ("./y", Build),
        ("python3 b.py", Build),
        ("python3 say.py", Nothing),
        ("source build.sh", Build),
        (". ./build.sh", Build),
        ("bash outer.sh", Build),
        ("bash looped.sh", Build),
        ("bash link.sh", Build),
        // A symlink into scripts/: judged by the repo script's header.
        ("bash cg-link", Build),
        ("bash cdo.sh", Cdo),
        ("bash loop1", Nothing),
        ("bash c2.sh", Nothing),
        ("bash c1.sh", Unknown),
        // The same file in two folders: read in each (the memo keys on cwd). The
        // folders are absolute here and below: a relative `cd` is unknown from the
        // folders it does not exist from (TLS-270, the rows by mkdir newd).
        ("cd @T@/fx/d1 && bash run.sh", Nothing),
        ("cd @T@/fx/d2 && bash run.sh", Build),
        (
            "cd @T@/fx/d1 && bash run.sh && cd @T@/fx/d2 && bash run.sh",
            Build,
        ),
        // A `cd` that may fail (`;`): both folders are read (review r2, the union).
        ("cd @T@/fx/d1; bash run.sh", Nothing),
        ("cd @T@/fx/d2; bash run.sh", Build),
        // Review r3: a literal folder change anywhere on the line (a subshell, a
        // group, a substitution, after the script, pushd, env -C, an eval) adds
        // its folder; every relative script is read from every folder.
        ("(cd @T@/fx/d1; bash run.sh)", Nothing),
        ("(cd @T@/fx/d2; bash run.sh)", Build),
        ("{ cd @T@/fx/d2; }; bash run.sh", Build),
        ("echo $(cd @T@/fx/d2); bash run.sh", Build),
        ("bash run.sh; cd @T@/fx/d2", Build),
        ("pushd @T@/fx/d2; bash run.sh", Build),
        ("env -C @T@/fx/d2 bash run.sh", Build),
        // One the guard cannot read: a relative script unknown.
        ("cd \"$X\"; bash run.sh", Unknown),
        ("popd; bash run.sh", Unknown),
        ("CDPATH=/x; cd d1 && bash run.sh", Unknown),
        // `[[ ]]` is a test in bash, words in dash and with no `#!`.
        ("./dbl", Nothing),
        ("./dashy", Unknown),
        ("./noshebang", Unknown),
        ("./bunny", Unknown),
        ("bash missing.sh", Unknown),
        ("bash dir.sh", Unknown),
        ("bash big.sh", Unknown),
        ("bash locked.sh", Unknown),
        // Written earlier on the same line: its text is not the one that runs.
        ("echo cargo build > new.sh; bash new.sh", Unknown),
        ("cat build.sh; bash build.sh", Build),
        ("/usr/bin/git status", Nothing),
        ("bash -n build.sh", Nothing),
        (
            "TREE_SITTER_AL_PATH=/work/src/tree-sitter-al kraken coord status",
            Nothing,
        ),
        ("PATH=@T@/fx:$PATH kraken coord status", Nothing),
        // A bare name found in the line's PATH= folder is read.
        ("PATH=@T@/fx:$PATH x", Build),
        // Review r1: code counts at a process call's program argument only.
        ("python3 drv.py", Nothing),
        (
            "python3 - <<'EOF'\nimport subprocess\n# read the source file list\nprint(subprocess.run([\"git\",\"log\",\"-1\"]))\nEOF",
            Nothing,
        ),
        ("python3 helper.py", Build),
        ("python3 exe.py", Build),
        ("ROOT=/x python3 join.py", Build),
        ("python3 args.py", Nothing),
        ("python3 args-cargo.py", Unknown),
        // D1's build runners, by name or path.
        ("make test", Build),
        ("/usr/bin/make -C x all", Build),
        // make runs `+` recipes under -n (sol r2): a build; --version only prints.
        ("make -n all", Build),
        ("make --version", Nothing),
        ("just test", Build),
        ("just --list", Nothing),
        ("npm run build", Build),
        ("yarn --cwd x test", Build),
        ("pnpm install", Nothing),
        // BASH_ENV runs before a bare PATH hit that is a shell script (sol r1).
        (
            "PATH=@T@/fx/pbin:$PATH BASH_ENV=@T@/fx/build-env drv",
            Build,
        ),
        ("PATH=@T@/fx/pbin:$PATH drv", Nothing),
        // A `cd` that may not run: both folders, to the line's end (sol r1, r2).
        ("false && cd @T@/fx/d2 && bash run.sh; bash run.sh", Build),
        ("cd @T@/fx/d1 && bash run.sh; bash w.sh", Nothing),
        // A `cd` in an eval (joins the line's folders: r3) or a sourced file (Fable
        // r1; r4: the sourced text is read into the line, so its folder joins).
        ("eval 'cd @T@/fx/d2'; bash run.sh", Build),
        ("source cd.sh; bash run.sh", Build),
        // A write inside `bash -c` earlier on the line (Fable r1).
        ("bash -c 'echo cargo build > new.sh'; bash new.sh", Unknown),
        // A heredoc written then run on the same line: its body is read (Fable r1).
        ("cat > hd.py <<'EOF'\nprint(1)\nEOF\npython3 hd.py", Nothing),
        (
            "cat > hd.py <<'EOF'\nimport subprocess\nsubprocess.run(['cargo', 'build'])\nEOF\npython3 hd.py",
            Build,
        ),
        // A script path made with the line's own variable is read (Fable r1). The
        // hook's environment does not set D: empty there, `/run.sh` is missing and
        // runs nothing (r3, rule 2; an inherited D: below the table).
        ("D=@T@/fx; bash $D/run.sh", Nothing),
        ("D=@T@/fx; bash $D/build.sh", Build),
        // Review r3, rule 2: every value any form gives it, before or after.
        // A D nothing sets is a command-line unknown (refused as a build is), so
        // these use cdo.sh: only reading the values finds fx/cdo.sh.
        ("bash $D/cdo.sh; D=@T@/fx", Cdo),
        ("for D in @T@/fx/safe @T@/fx; do bash $D/cdo.sh; done", Cdo),
        ("echo ${D:=@T@/fx}; bash $D/cdo.sh", Cdo),
        ("bash \"$D/risky.sh\"; D=@T@/fx/safe", Nothing),
        // A value the guard cannot read, given by the line itself: ⟨TLS-276 item
        // 12⟩ a file unknown (it may name a CDO script), no longer a line unknown.
        ("read D; bash $D/run.sh", Unknown),
        ("printf -v D %s x; bash $D/run.sh", Unknown),
        // pwsh reads the file it is given (Fable r1).
        ("pwsh -File ok.ps1", Nothing),
        ("pwsh -NoProfile build.sh", Build),
        ("pwsh -Command 'cargo build'", Build),
        ("bash nul.sh", Unknown),
        // Review r2, the union rule: every reading the shell may take is read.
        // A `cd` that may not run, or may fail.
        ("false && cd @T@/fx/safe && : || bash risky.sh", Build),
        ("true || cd @T@/fx/safe && bash risky.sh", Build),
        // Line-wide (r3): the start folder is read too, even after `cd && `.
        ("cd @T@/fx/safe && bash risky.sh", Build),
        ("cd @T@/fx/safe; bash risky.sh", Build),
        ("cd @T@/fx/safe && true; bash risky.sh", Build),
        ("cd @T@/fx/d1 && cd @T@/fx/d2 && bash run.sh", Build),
        // A heredoc write that may be skipped: the old file and the body.
        (
            "false && cat > risky.sh <<'EOF'\necho ok\nEOF\nbash risky.sh",
            Build,
        ),
        // A write never replaces the file (r3, rule 3): the old text and the body.
        ("cat > risky.sh <<'EOF'\necho ok\nEOF\nbash risky.sh", Build),
        ("cat > ok.sh <<'EOF'\ncargo build\nEOF\nbash ok.sh", Build),
        (
            "set -C; cat > risky.sh <<'EOF'\necho ok\nEOF\nbash risky.sh",
            Build,
        ),
        (
            "cat > risky.sh <<'EOF' &\necho ok\nEOF\nbash risky.sh",
            Build,
        ),
        (
            "f() { cat > risky.sh <<'EOF'\necho ok\nEOF\n}; f; bash risky.sh",
            Build,
        ),
        // A write in another folder (sol r3): the absolute script's old text too.
        (
            "cd safe; cat > risky.sh <<'EOF'\necho ok\nEOF\nbash @T@/fx/risky.sh",
            Build,
        ),
        // A write inside a heredoc's substitution (Fable r3).
        (
            "cat <<EOF\n$(echo cargo build > new.sh)\nEOF\nbash new.sh",
            Unknown,
        ),
        // A process call's literal cwd= and the current folder.
        (
            "python3 -c 'import subprocess,sys; subprocess.run([sys.executable, \"run.py\"], cwd=\"@T@/fx/build\")'",
            Build,
        ),
        // BASH_ENV from the folder of the part that starts the shell.
        (
            "PATH=@T@/fx/pbin:$PATH BASH_ENV=./build-env drv; cd @T@/fx/safe && true",
            Build,
        ),
        // An assignment that may not run leaves D as it was: unset here, which the
        // shell's profile may set, so a timing refuses it (TLS-277, the B2 rule of
        // TLS-276 r1; it was Nothing, read through safe/ only).
        ("false && D=@T@/fx/safe; bash $D/risky.sh", Build),
        // A command substitution is read from every folder (Fable r2, r3).
        ("cd @T@/fx/d2 && echo \"$(bash run.sh)\"", Build),
        ("cd @T@/fx/d2 && out=`bash run.sh`", Build),
        // Each by occurrence: two equal ones are two (sol r3).
        (
            "echo \"$(python3 run.py)\"; cd @T@/fx/build && echo \"$(python3 run.py)\"",
            Build,
        ),
        // An absolute script runs from every folder of the line (sol r3).
        ("cd @T@/fx/build; bash @T@/fx/drv-run.sh", Build),
        ("bash @T@/fx/drv-run.sh", Nothing),
        // Code (review r2): import aliases; docstrings and comments are no calls;
        // a list the code changes is unread; a call the guard cannot read counts
        // when a string names a guarded command or the CDO workspace.
        ("python3 alias.py", Build),
        ("python3 alias3.py", Build),
        ("python3 append.py", Unknown),
        ("python3 comment.py", Nothing),
        ("python3 doc-real.py", Build),
        ("python3 sh.py", Unknown),
        ("python3 r25.py target/release-fast/alsem", Unknown),
        (
            "python3 mcp.py --alsem x/alsem --ws /work/src/cdo-baseline/Cloud",
            Unknown,
        ),
        ("python3 word.py build", Unknown),
        ("python3 imp.py", Build),
        ("perl pipe.pl", Build),
        ("ruby sys.rb", Build),
        // Code, review r3 (rule 5): a string holding call text is no call; the
        // program by keyword; aliases; chdir and cwd join the folders; `**opts`
        // or a chdir it cannot read makes a relative script unknown; a
        // triple-quoted argument is no docstring; imports and `-m` beside the
        // file or in the line's folders; node's `{cwd: ...}`.
        ("python3 str.py", Nothing),
        ("python3 kwargs.py", Build),
        ("python3 al2.py", Build),
        ("python3 bound.py", Build),
        ("python3 multi.py", Build),
        ("python3 fromp.py", Build),
        ("python3 chdir.py", Build),
        ("python3 chdir2.py", Unknown),
        ("python3 kwcwd.py", Unknown),
        ("python3 shcwd.py", Build),
        ("python3 tri.py", Build),
        ("python3 tri2.py", Unknown),
        ("python3 cyc1.py", Build),
        ("python3 pkgimp.py", Build),
        ("python3 -m pkg.mod", Build),
        ("python3 -c 'from pkg import mod'", Build),
        ("node n1.js", Build),
        // Review r4, one chain of texts, down: a write on the line reaches a
        // wrapper's command and a driver (Fable P1-1).
        (
            "cat > run.sh <<'EOF'\ncargo build\nEOF\n@REPO@/scripts/instr-count -- bash run.sh",
            Build,
        ),
        (
            "cat > run.sh <<'EOF'\ncargo build\nEOF\nbash drv2.sh",
            Build,
        ),
        ("echo cargo build > run.sh; bash drv2.sh", Unknown),
        // A folder the guard cannot read reaches an absolute driver's relative
        // script (sol P1-2, Fable P2-2); a `cd` with a value the line gives is
        // read through it (P3).
        ("cd \"$X\"; bash @T@/fx/drv2.sh", Unknown),
        ("cd \"$(pwd)/d2\" && bash @T@/fx/drv2.sh", Unknown),
        ("X=@T@/fx/d2; cd \"$X\"; bash @T@/fx/drv2.sh", Build),
        ("X=@T@/fx/d1; cd $X && bash run.sh", Nothing),
        // A `cd` into a folder that does not exist (yet): unknown. A KNOWN FALSE
        // REFUSAL when the line makes it, carded TLS-271 (as are a `for` head read
        // as writes and a sourced `cd "$(dirname "${BASH_SOURCE[0]}")"`).
        ("mkdir -p newd && cd newd && bash run.sh", Unknown),
        // TLS-270: a relative `cd` must lead to an existing folder from EVERY folder
        // of the line, not just one: the line may make the one it reaches (here each
        // builds, master allowed each under a timing). The task's repro (`../x.sh`
        // from n1/n1 is n1/x.sh), Fable's TLS-262 r1 P1-1, and a `cd b` that runs from
        // the start folder while only ga/gb exists (gb/x.sh is n1/x.sh's copy).
        ("mkdir -p n1/n1 && cd n1 && cd n1 && bash ../x.sh", Unknown),
        (
            "mkdir -p fa/fb; echo cargo build > fa/fb/run.sh; cd fa; cd fb; bash run.sh",
            Unknown,
        ),
        ("cp -r n1 gb; (cd ga); cd gb; bash x.sh", Unknown),
        // A relative folder in code joins the same rule (no build/build).
        (
            "python3 -c 'import subprocess; subprocess.run([\"bash\", \"run.sh\"], cwd=\"build\")'",
            Unknown,
        ),
        // KNOWN FALSE REFUSALS, carded (TLS-270): the folders have no order, so a
        // `cd` may run twice (d1/d1) or without the one before it (./gb). Every
        // `cd <folder> && <relative script>` whose target is not a folder from
        // every folder of the line is one.
        ("cd d1 && bash run.sh", Unknown),
        ("cd ga && cd gb && bash run.sh", Unknown),
        ("cd @T@/fx/d1 && cd ../d2 && bash run.sh", Unknown),
        // Absolute folders and a lone `..` keep today's verdict; `..` is read from
        // the folder a `cd` reached (Fable P3-1).
        ("cd @T@/fx/ga && cd @T@/fx/ga/gb && bash run.sh", Nothing),
        ("cd @T@/fx/d1 && cd .. && bash run.sh", Nothing),
        ("cd @T@/fx/ga/gb && cd .. && bash only.sh", Build),
        // A `for` head's words are maybe-writes: a body that writes `$s` in a form
        // the guard cannot read (sed's `w`) is caught by them (TLS-262 review r1).
        ("for s in run.sh new.sh; do bash $s; done", Unknown),
        (
            "for s in run.sh; do sed -n \"w $s\" @T@/fx/build.sh; bash $s; done",
            Unknown,
        ),
        // `${N:-w}` is N's values or w (TLS-262): a write through it is read.
        ("echo cargo build > ${OUT:-run.sh}; bash run.sh", Unknown),
        (
            "OUT=run.sh; echo cargo build > ${OUT:-zz.sh}; bash run.sh",
            Unknown,
        ),
        // Only a write gains that reading: a script or folder through it stays
        // unknown, as on master (Fable r2: `let` sets S=2, an empty D is `cd`).
        ("S=1; let S=2; bash d${S:-1}/w.sh", Build),
        ("D=; cd ${D-d1} && bash run.sh", Unknown),
        // Up: a sourced file's values and `cd`s join the text that sources it,
        // at any depth (Fable P2-4).
        ("D=d1; source setd.sh; bash $D/w.sh", Build),
        ("D=d1; bash $D/w.sh", Nothing),
        ("bash srcdrv.sh", Build),
        // PATH: each value searched on its own, the hits unioned (sol P1-1); one
        // set inside an eval counts (P3).
        (
            "PATH=@T@/fx/psafe:$PATH; PATH=@T@/fx/pbuild:$PATH; pdrv",
            Build,
        ),
        ("PATH=@T@/fx/psafe:$PATH; pdrv", Nothing),
        ("eval 'PATH=@T@/fx/pbuild:$PATH'; pdrv", Build),
        // A write target with a variable, through its values (sol P1-3).
        (
            "out=run.sh; printf '%s\\n' 'cargo build' > \"$out\"; bash run.sh",
            Unknown,
        ),
        // `D+=` makes D unknown, not a command (P3); ⟨TLS-276 item 12⟩ a file unknown.
        ("D=@T@/fx/safe; D+=/x; bash $D/cdo.sh", Unknown),
        // Code: an f-string or `+` folder is unknown (Fable P2-3); a helper's
        // parameter has no literal (Fable P2-1); a call that runs the file's own
        // arguments reads them (sol P2-1).
        ("python3 fcwd.py", Unknown),
        ("python3 pluscwd.py", Unknown),
        ("python3 shadow4.py", Unknown),
        ("python3 retry.py @T@/fx/lbd", Build),
        (
            "python3 - @T@/fx/lbd <<'EOF'\nimport subprocess, sys\nsubprocess.run(sys.argv[1:])\nEOF",
            Build, // a command-line unknown: refused as a build is
        ),
        // Not writes (Fable P1-2): run, then remove, stage or move; read-only
        // commands.
        ("bash run.sh; rm run.sh", Nothing),
        (
            "cat > p.py <<'EOF'\nprint(1)\nEOF\npython3 p.py; rm -f p.py",
            Nothing,
        ),
        ("bash run.sh && git add run.sh", Nothing),
        ("bash run.sh; mv run.sh old.sh", Nothing),
        ("sed -n 1,5p run.sh; bash run.sh", Nothing),
        ("awk 1 run.sh; bash run.sh", Nothing),
        ("python3 -m py_compile say.py && python3 say.py", Nothing),
        ("sed -i s/echo/cargo/ run.sh; bash run.sh", Unknown),
        // Review r5. A PATH the guard cannot read leaves a system tool to the
        // environment's PATH (Fable P1-1); a name only it could find stays unknown.
        ("source venv/bin/activate && python3 -c 'print(1)'", Nothing),
        // The stock activate: a KNOWN FALSE REFUSAL, carded TLS-271 (its `cygpath`).
        (
            "source venv2/bin/activate && python3 -c 'print(1)'",
            Unknown,
        ),
        // `${N:-w}` is not read when N's value may be a literal `$...` or w has a
        // `~` (TLS-262 review r1, sol 7): command-line unknowns, refused as a build is.
        (
            "S='$PATH'; PATH=\"${S:-/usr/bin}:$PATH\"; slotprobe262",
            Build,
        ),
        ("N=; PATH=${N:-~/bin}:$PATH; slotprobe262", Build),
        // Bash searches the folder literally named `$HOME`, which builds.
        (
            "S='$HOME'; PATH=\"${S:-/usr/bin}:$PATH\"; slotprobe262",
            Build,
        ),
        (
            "source venv3/bin/activate && python3 -c 'print(1)'",
            Nothing,
        ),
        ("source venv3/bin/activate && pdrv", Build),
        ("export PATH=\"$(pwd)/bin:$PATH\"; git status", Nothing),
        ("PATH=\"$(npm bin):$PATH\" git status", Nothing),
        ("PATH=$X:$PATH; pdrv", Build), // a command-line unknown: refused as a build is
        ("export PATH=\"$(pwd)/psafe:$PATH\"; pdrv", Nothing),
        // `export PATH` keeps PATH (an empty one would search the current folder).
        ("export PATH; x", Nothing),
        // Folders the guard cannot read count once (else 4 values make over 16 PATHs).
        (
            "PATH=\"$(npm bin):$PATH\"; PATH=\"$(pwd -P)/b:$PATH\"; PATH=\"$(dirname /x/y)/bin:$PATH\"; PATH=\"$(npm root)/x:$PATH\"; git status",
            Nothing,
        ),
        // A sourced file's values reach every command and folder of the text
        // that sources it (sol P1-2).
        ("source ./ws.env; alsem analyze \"$WS\"", Cdo),
        (
            "D=@T@/fx/safe; source setd.sh; cd \"$D\"; bash run.sh",
            Build,
        ),
        // `env VAR=...` gives a value (sol P1-3).
        ("env PATH=@T@/fx/pbuild:$PATH pdrv", Build),
        // `cp`/`mv` write the source's text into the destination file, a
        // folder's included (P1-4).
        ("cp build.sh d1/; bash d1/build.sh", Build),
        ("cp build.sh new2.sh; bash new2.sh", Build),
        ("cp run.sh new3.sh && bash new3.sh", Nothing),
        ("mv build.sh d1/ && bash d1/build.sh", Build),
        // git's options before the subcommand (P1-5).
        ("bash run.sh && git -C . add run.sh", Nothing),
        ("git -c color.ui=never add run.sh && bash run.sh", Nothing),
        // A value through another variable (Fable P2-1): a write elsewhere is not
        // this script; one the guard cannot follow matches by its last part.
        (
            "S=@T@/fx/safe; out=$S/run.sh; echo cargo build > \"$out\"; bash run.sh",
            Nothing,
        ),
        (
            "out=$(echo .)/run.sh; echo cargo build > \"$out\"; bash run.sh",
            Unknown,
        ),
        (
            "S=@T@/fx; out=$S/run.sh; echo cargo build > \"$out\"; bash run.sh",
            Unknown,
        ),
        (
            "S=@T@/fx; out=$S/new9.sh; cat > \"$out\" <<'EOF'\necho hi\nEOF\nbash @T@/fx/new9.sh",
            Nothing,
        ),
        // $PWD is each folder of the line (Fable P2-2). ⟨TLS-274⟩ Unknown: `cd d2`
        // from d2 does not exist (TLS-270), so the folder $PWD names is not known.
        ("cd d2 && bash $PWD/w.sh", Unknown),
        // A line-set variable's empty reading is no folder change (Fable P2-3).
        ("WT=@T@/fx; cd $WT/d2 && bash run.sh", Build),
        // Code's own arguments: from the first, and at a command word (Fable P3).
        ("python3 retry.py git log -- d1/run.sh", Nothing),
        ("python3 retry.py --tries 3 cargo build", Build),
        // An awk comparison writes nothing; a print into a file does (P2).
        ("awk '$1 > 5' run.sh; bash run.sh", Nothing),
        ("awk '{print > \"run.sh\"}' x; bash run.sh", Unknown),
        // Review r5, from the lane's real commands: a `$P` the line gives a value
        // is no word to drop (`run` is not the script); a word naming the script
        // through a value is no write of it; perf runs its command; a write after
        // a run, in a text that runs in order, does not reach it (with `&` it may);
        // an array value is no subshell; a repo script named in code that starts no
        // process runs nothing.
        ("P=@T@/fx/say.py; python3 $P run", Nothing),
        ("P=@T@/fx/say.py; python3 $P a; python3 $P b", Nothing),
        ("perf stat -x, cargo build", Build),
        ("bash run.sh; python3 say.py run.sh", Nothing),
        ("bash run.sh & python3 say.py run.sh", Unknown),
        // Review r6 (sol B1-B4, Fable cards 1-3 and 6): a loop after `{`, a
        // backgrounded subshell, a file run twice or leaving a job: no order. A
        // copy's source as the line leaves it. An inherited `$P`. A source inside a
        // sourced file. A copied alsem judged by its name.
        (
            "{ for i in 1 2; do bash run.sh; printf '%s\\n' 'cargo build' > run.sh; done; }",
            Unknown,
        ),
        ("(bash run.sh) & cp build.sh run.sh", Build),
        ("bash twice.sh; bash twice.sh", Build),
        ("bash bgdrv.sh; cp build.sh run.sh", Build),
        (
            "printf '%s\\n' 'cargo build' > src.sh; cp src.sh x2.sh; bash x2.sh",
            Unknown,
        ),
        (
            "cat > old.sh <<'EOF'\ncargo build\nEOF\ncp old.sh new4.sh; bash new4.sh",
            Build,
        ),
        ("P=@T@/fx/build.sh; export P; bash inh.sh", Unknown),
        ("source ./souter.sh", Cdo),
        (
            "cp d3/alsem d3/before && d3/before analyze /work/src/cdo-baseline/Cloud",
            Cdo,
        ),
        ("cp d3/alsem d3/before && d3/before --version", Nothing),
        ("p+=($!); echo x", Nothing),
        (
            "python3 -c \"import ast; ast.parse(open('scripts/cdo-speed').read())\"",
            Nothing,
        ),
        // TLS-274, one rule a group. R1: a bare name by a relative PATH folder is
        // unknown when the folders are (an absolute PATH folder is not).
        (
            "PATH=../bin:$PATH; mkdir -p n1/n1; cd n1; cd n1; tool",
            Unknown,
        ),
        ("PATH=bin:$PATH; cd \"$(pwd)/n1\" && tool", Unknown),
        ("PATH=bin:$PATH; cd \"${D:-$PWD}/n1\" && tool", Unknown),
        ("PATH=bin:$PATH; D=$PWD; env -C \"$D/n1\" tool", Unknown),
        ("cd \"$(pwd)/n1\" && bash @T@/fx/pathdrv.sh", Unknown),
        ("PATH=@T@/fx/bin:$PATH; cd \"$X\"; tool", Nothing),
        // R1b (review r1, N1): so is a PATH folder made from $PWD, when the folders
        // are unknown or the line sets PWD; not when they are known.
        ("cd \"$(pwd)/n1\" && PATH=$PWD/bin:$PATH && tool", Unknown),
        ("PWD=@T@/fx/n1; PATH=$PWD/bin:$PATH; tool", Unknown),
        ("cd @T@/fx/n1 && PATH=$PWD/bin:$PATH && tool", Build),
        // R2: a module `-c`/`-m` code finds in its folder; a file's is beside it.
        ("cd \"$(pwd)/n1\" && python3 -c 'import mod274'", Unknown),
        (
            "D=$PWD; cd \"$D/n1\" && python3 -c 'import mod274'",
            Unknown,
        ),
        ("cd \"$X\" && python3 @T@/fx/imp274.py", Nothing),
        // R3: a script path through $PWD: unknown when the folders are (a), when
        // the guard cannot read it (b), or when the line sets PWD (c).
        (
            "mkdir -p n1/n1 && cd n1 && cd n1 && bash $PWD/../x.sh",
            Unknown,
        ),
        (
            "mkdir -p n1/n1 && cd n1 && cd n1 && bash \"$(pwd)/../x.sh\"",
            Unknown,
        ),
        ("bash ${PWD#x}/c274.sh", Unknown),
        ("cd n1; cd -; bash $OLDPWD/c274.sh", Unknown),
        ("PWD=@T@/fx/n1; bash $PWD/c274.sh", Unknown),
        ("declare -x PWD; bash $PWD/cdo.sh", Cdo),
        ("cd @T@/fx/n1 && bash $PWD/x.sh", Build),
        // R3 through a variable's value (review r1, N2).
        (
            "mkdir -p n1/n1 && cd n1 && cd n1 && D=$PWD && bash $D/../x.sh",
            Unknown,
        ),
        ("PWD=@T@/fx/n1; D=$PWD; bash $D/c274.sh", Unknown),
        // R4: a `$PWD` in a `cd` target is each folder, not the start folder alone.
        ("cd \"$PWD/m1\" && cd \"$PWD/m1\" && bash run.sh", Unknown),
        // R5: ... and unknown when the line sets PWD.
        ("PWD=@T@/fx/d2; cd \"$PWD\"; bash run.sh", Unknown),
        // R6: a PWD set behind a keyword (`{ local PWD=...`).
        (
            "f() { local PWD=@T@/fx/n1; bash $PWD/c274.sh; }; f",
            Unknown,
        ),
        // ... and a PWD emptied there (review r1, N3: `$PWD/c274.sh` is `/c274.sh`).
        ("f() { unset PWD; bash $PWD/c274.sh; }; f", Unknown),
        // R7: `..` taken physically too (lk/.. is far/).
        ("env -C lk/.. bash run.sh", Build),
        ("cd @T@/fx/lk && cd -P .. && bash run.sh", Build),
        (
            "python3 -c 'import os, subprocess; os.chdir(\"@T@/fx/lk\"); os.chdir(\"..\"); subprocess.run([\"bash\", \"run.sh\"])'",
            Build,
        ),
        // R8: joined short options and sudo's folder.
        ("env -iC @T@/fx/d2 bash run.sh", Build),
        ("sudo -D @T@/fx/d2 bash run.sh", Build),
        ("sudo --chdir=@T@/fx/d2 bash run.sh", Build),
        // R9: `env -S`'s value holds env's options.
        ("env -S\"-C @T@/fx/d2 bash run.sh\"", Build),
        ("env --split-string=\"-C @T@/fx/d2 bash run.sh\"", Build),
        // R10-R12, code: a word-list `env -C`, os.fchdir, Popen's positional cwd.
        (
            "python3 -c 'import subprocess; subprocess.run([\"env\", \"-C\", \"@T@/fx/d2\", \"bash\", \"run.sh\"])'",
            Build,
        ),
        (
            "python3 -c 'import os, subprocess; os.fchdir(3); subprocess.run([\"bash\", \"run.sh\"])'",
            Unknown,
        ),
        (
            "python3 -c 'import subprocess; subprocess.Popen([\"bash\", \"run.sh\"], -1, None, None, None, None, None, True, False, \"@T@/fx/d2\")'",
            Unknown,
        ),
        // TLS-276, one rule a group (item 10 moved to TLS-277). Item 1a: sudo's `-h HOST` / `--host HOST` read both ways.
        ("sudo -h host bash cdo.sh", Cdo),
        ("sudo --host h bash cdo.sh", Cdo),
        ("sudo -hhost bash cdo.sh", Cdo),
        ("sudo -h cargo build", Build),
        // Item 1b: `sudo -s`/`-i` run their words as a command line, or stdin.
        ("sudo -s 'bash cdo.sh'", Cdo),
        ("sudo --shell 'cargo build'", Build),
        ("sudo -s <<'EOF'\ncargo build\nEOF", Build),
        // Item 1c: `sudo -R` and `sudo -i` run in a folder the guard does not follow.
        ("sudo -R /x bash run.sh", Unknown),
        ("sudo -i bash run.sh", Unknown),
        // Item 2: a positional cwd of run/call/check_*, or `*a`.
        (
            "python3 -c 'import subprocess; subprocess.check_call([\"bash\", \"run.sh\"], -1, None, None, None, None, None, True, False, \"@T@/fx/d2\")'",
            Unknown,
        ),
        (
            "python3 -c 'import subprocess; subprocess.run([\"bash\", \"run.sh\"], *a)'",
            Unknown,
        ),
        // Item 3: python finds modules in its folder for stdin code and a
        // relative PYTHONPATH.
        ("cd \"$X\" && python3 < @T@/fx/imp274.py", Unknown),
        (
            "cd \"$X\" && PYTHONPATH=. python3 @T@/fx/imp274.py",
            Unknown,
        ),
        // Item 4: code that loads a file by name, from an unknown folder.
        ("cd \"$X\" && node -e 'require(\"./x\")'", Unknown),
        (
            "cd \"$X\" && python3 -c 'exec(open(\"x.py\").read())'",
            Unknown,
        ),
        // Item 5: a chroot, a chdir reached by name.
        (
            "python3 -c 'import os, subprocess; os.chroot(\"/x\"); subprocess.run([\"bash\", \"c274.sh\"])'",
            Unknown,
        ),
        (
            "python3 -c 'import os, subprocess; getattr(os, \"fchdir\")(3); subprocess.run([\"bash\", \"c274.sh\"])'",
            Unknown,
        ),
        // Item 6: other reads of the shell's folder.
        ("cd n1 && bash $(pwd -P)/c274.sh", Unknown),
        ("cd n1 && bash ${DIRSTACK[0]}/c274.sh", Unknown),
        // Item 7: a variable set by a name the guard cannot read, or a nameref.
        ("A=PWD; declare $A=@T@/fx/n1; bash $PWD/c274.sh", Unknown),
        ("declare -n R=PWD; R=@T@/fx/n1; bash $PWD/c274.sh", Unknown),
        ("A=PATH; declare $A=@T@/fx/dc/bin:$PATH; tool", Unknown),
        // Item 11: `PATH+=` gives its appended values.
        ("PATH+=:@T@/fx/dc/bin; tool", Cdo),
        // Item 12: a script path through two variables is read; a value the
        // line gives unreadably, or too deep, is a file unknown.
        ("D=@T@/fx/n1; S=c274.sh; bash $D/$S", Cdo),
        ("read D <<< \"@T@/fx/n1\"; bash $D/c274.sh", Unknown),
        (
            "A=@T@/fx/n1; B=$A; C=$B; D=$C; E=$D; bash $E/c274.sh",
            Unknown,
        ),
        // Item 13: TLS-274's rules without a row. N1 through a variable; the
        // emptying words besides `unset`.
        ("cd \"$X\" && D=$PWD && PATH=$D/bin:$PATH && tool", Unknown),
        ("f() { local PWD; bash $PWD/c274.sh; }; f", Unknown),
        ("f() { declare PWD; bash $PWD/c274.sh; }; f", Unknown),
        ("f() { typeset PWD; bash $PWD/c274.sh; }; f", Unknown),
        // ... the same behind `builtin`, where only the declaring word marks PWD
        // (TLS-277 reads a leading `local` itself).
        ("f() { builtin local PWD; bash $PWD/c274.sh; }; f", Unknown),
        (
            "f() { builtin declare PWD; bash $PWD/c274.sh; }; f",
            Unknown,
        ),
        (
            "f() { builtin typeset PWD; bash $PWD/c274.sh; }; f",
            Unknown,
        ),
        // r1, B1: a value of D the guard cannot read: `${D:-w}` is still read
        // through `w` (D empty runs fx/cdo.sh).
        ("D=$X; bash ${D:-@T@/fx}/cdo.sh", Cdo),
        // r1, C1: the first command of a `function NAME {` body.
        ("function f { bash cdo.sh; }; f", Cdo),
        ("function f { cargo build; }; f", Build),
        // ... so a script it writes is read as written (r2, accepted class: judged
        // as the command typed directly; master: a script written earlier).
        (
            "function f { cat > run.sh <<'EOF'\nbash @T@/fx/cdo.sh\nEOF\n}; f; bash run.sh",
            Cdo,
        ),
        (
            "function f { cat > run.sh <<'EOF'\ncargo build\nEOF\n}; f; bash run.sh",
            Build,
        ),
        // TLS-277 item 0: a command after a reserved word (`{`, `do`, `then`, a
        // function body) gives its values too.
        ("{ PATH=@T@/fx/dc/bin:$PATH; tool; }", Cdo),
        ("f() { PATH=@T@/fx/n1/bin:$PATH; tool; }; f", Build),
        ("f() { PATH=@T@/fx/dc/bin:$PATH; }; f; tool", Cdo),
        (
            "for PWD in @T@/fx/dc; do PATH=$PWD/bin:$PATH; tool; done",
            Unknown,
        ),
        (
            "if false; then :; else export PATH=@T@/fx/dc/bin:$PATH; tool; fi",
            Cdo,
        ),
        ("{ { PATH=@T@/fx/n1/bin:$PATH; tool; }; }", Build),
        ("{ D=@T@/fx/dc; bash $D/c276.sh; }", Cdo),
        // ... and such an assignment may not run (TLS-276 r1, B2): in an `if`/`while`
        // body, a function, after `&&`, the variable is read through its values and as
        // unset, and an unset D is unknown under a timing. One that always runs is enough.
        ("if false; then D=@T@/fx/safe; fi; bash $D/risky.sh", Build),
        (
            "if false; then D=@T@/fx/n1; fi; cd $D && bash build.sh",
            Unknown,
        ),
        // (split: slot_tests_own_their_spawns_and_bound_their_polls reads the source)
        (
            concat!("whi", "le false; do D=@T@/fx/safe; done; bash $D/risky.sh"),
            Build,
        ),
        ("f() { D=@T@/fx/safe; }; f; bash $D/risky.sh", Build),
        (
            "D=@T@/fx/safe; if false; then D=@T@/fx; fi; bash $D/risky.sh",
            Build,
        ),
        (
            "if true; then D=@T@/fx/safe; else D=@T@/fx; fi; bash $D/risky.sh",
            Build,
        ),
        (
            "if false; then :; D=@T@/fx/safe; fi; bash $D/risky.sh",
            Build,
        ),
        ("(A=-n); bash $A cdo.sh", Cdo),
        ("A=-n | true; bash $A cdo.sh", Cdo),
        ("D=@T@/fx/safe; bash $D/risky.sh", Nothing),
        ("for D in @T@/fx/safe; do bash $D/risky.sh; done", Nothing),
        // ... a prefix or `env` assignment sets it for that command only.
        ("D=@T@/fx/safe true; bash $D/risky.sh", Build),
        // ... a word that may expand to nothing is also read dropped, when every
        // assignment of it may not run (Fable r2 on TLS-276, R2-B1: `$DRY` empty runs
        // `bash cdo.sh`; master's `false && A=-n` form too).
        ("if [ -n \"$DRY\" ]; then A=-n; fi; bash $A cdo.sh", Cdo),
        ("{ A=-n; }; bash $A cdo.sh", Cdo),
        ("f() { A=-n; }; bash $A cdo.sh", Cdo),
        ("if false; then A=--version; fi; bash $A cdo.sh", Cdo),
        ("if false; then A=--help; fi; python3 $A exe.py", Build),
        ("false && A=-n; bash $A cdo.sh", Cdo),
        // ... a command first after a reserved word may not run, as on master
        // (R2-2, R2-3: `!`, `time`, an `else` the walk may not see).
        ("! D=@T@/fx/safe; bash $D/risky.sh", Build),
        ("time D=@T@/fx/safe; bash $D/risky.sh", Build),
        ("! D=@T@/fx/n1; cd $D && bash build.sh", Unknown),
        (
            "if A; then coproc if c; then :; fi; else D=@T@/fx/safe; fi; bash $D/risky.sh",
            Build,
        ),
        // ... `coproc NAME {`/`coproc if` opens its block (master: Nothing).
        (
            "if A; then coproc N { :; }; D=@T@/fx/safe; fi; bash $D/risky.sh",
            Build,
        ),
        (
            "if A; then coproc if c; then :; fi; D=@T@/fx/safe; fi; bash $D/risky.sh",
            Build,
        ),
        // ... a `for` list that may be empty may leave D as it was (R2-4), and a
        // `select` ends at the end of stdin with its variable unset.
        (
            "if c; then D=@T@/fx/safe; fi; for D in; do :; done; bash $D/risky.sh",
            Build,
        ),
        ("for A in \"$@\"; do :; done; bash $A cdo.sh", Cdo),
        ("select A in -n; do break; done; bash $A cdo.sh", Cdo),
        // ... the walk skips a `case` subject (`case fi in`), and reads the body of
        // `f()` without braces as a function body.
        ("case fi in x) A=-n;; esac; bash $A cdo.sh", Cdo),
        ("f() for A in -n; do :; done; bash $A cdo.sh", Cdo),
        // ... a value that is only a variable that may be empty may be empty too,
        // itself included (`A=$A`), unless something sets it for certain.
        ("if c; then A=-n; fi; B=$A; bash $B cdo.sh", Cdo),
        ("A=$A; bash $A cdo.sh", Cdo),
        // ... a group-first `HOME=$HOME` is not read, as on master (r2, Fable R2-1).
        ("{ HOME=$HOME; }; timeout $HOME 9 cargo build", Build),
        ("{ HOME+=$HOME; }; timeout $HOME 9 cargo build", Build),
        // ... or a variable set nowhere (master: allowed under an untimed hold).
        ("B=$X; bash $B cdo.sh", Cdo),
        ("A=-n; A=$A; bash $A cdo.sh", Nothing),
        // ... past three levels a value is unknown, and may be empty.
        (
            "if c; then A=-n; fi; B=$A; C=$B; E=$C; F=$E; bash $F cdo.sh",
            Cdo,
        ),
        // ... and past three in may_be_empty alone (no whole-word `$X` to read again;
        // master allowed it under a timing).
        (
            "if c; then A=-n; fi; B=$A$A; C=$B$B; E=$C$C; F=$E$E; timeout $F 9 cargo build",
            Build,
        ),
        // ... a `$A` that arrives in another value is read in turn (r1, Fable B1;
        // master allowed its own `A=cdo.sh` form in every state), three levels deep;
        // one deeper is unknown.
        ("if c; then A=-n; fi; B=\"$A cdo.sh\"; bash $B", Cdo),
        ("A=cdo.sh; B=\"$A arg\"; bash $B", Cdo),
        (
            "if c; then A=-n; fi; B=\"$A x\"; C=\"$B\"; D=\"$C\"; E=\"$D\"; bash $E cdo.sh",
            Build,
        ),
        // ... a command left running, or piped with `|&`, may not run here.
        ("A=-n & bash $A cdo.sh", Cdo),
        ("A=-n |& true; bash $A cdo.sh", Cdo),
        // ... `env A=x` sets it for env's command only.
        ("env A=-n true; bash $A cdo.sh", Cdo),
        // ... an assignment after a `cd` that runs is read as running, as the guard
        // reads every folder change (one after `true &&` may not run).
        ("cd @T@/fx && D=@T@/fx/safe; bash $D/risky.sh", Nothing),
        ("true && D=@T@/fx/safe; bash $D/risky.sh", Build),
    ];
    let cmds: Vec<&str> = rows.iter().map(|r| r.0).collect();
    let check = |state: &str, who: &str, refused: &dyn Fn(Does) -> bool| {
        let answers = guard_many_at(&s, who, &cmds, &t);
        // Every row that disagrees, at once.
        let wrong: Vec<String> = rows
            .iter()
            .zip(answers)
            .filter(|((_, does), (code, _))| *code != Some(if refused(*does) { 2 } else { 0 }))
            .map(|((c, does), (code, text))| format!("{c} ({does:?}): {code:?} {text}"))
            .collect();
        assert!(wrong.is_empty(), "{state}, {who}:\n{}", wrong.join("\n"));
    };
    check("free", "B", &|_| false);
    let (code, text) = s.run("A", &["acquire", "orchestrator", "landing x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    check("its own untimed hold", "A", &|_| false);
    check("another's untimed hold", "B", &|d| {
        matches!(d, Cdo | Unknown)
    });
    // TLS-276 item 11 (r1): `PATH+=` is read through its values, so the refusal is
    // the CDO run, not only the unknown that the `+=` makes (the rows cannot tell
    // the two apart). The log line read is this call's own.
    let log_path = s.dir().join("guard-refusals.log");
    let before = std::fs::read_to_string(&log_path).unwrap_or_default();
    let line = format!("P={}/dc; PATH+=:$P/bin; tool", t.display());
    let (code, text) = guard_many_at(&s, "B", &[line.as_str()], &t).remove(0);
    assert_eq!(code, Some(2), "{text}");
    let log = std::fs::read_to_string(&log_path).unwrap();
    let new = log
        .strip_prefix(before.as_str())
        .expect("the log only grows");
    assert_eq!(new.lines().count(), 1, "{new}");
    assert!(new.contains(" hazard=cdo "), "{new}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let mut timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &[
            "acquire",
            "orchestrator",
            "speed",
            "--bind",
            &tpid,
            "--timed",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    for who in ["A", "B"] {
        check("timed", who, &|d| d != Nothing);
    }
    // An inherited value counts too (sol r3): the environment's D names fx, where
    // risky.sh builds; the line's later assignment names the harmless safe/.
    let inherited = |d: &str| {
        let input = serde_json::json!({
            "tool_name": "Bash",
            "session_id": "B",
            "cwd": t,
            "tool_input": { "command": format!("bash \"$D/risky.sh\"; D={}/safe", t.display()) },
        })
        .to_string();
        s.guard_raw_env(&input, &[("D", d)]).0
    };
    assert_eq!(inherited(&t.display().to_string()), Some(2), "inherited D");
    assert_eq!(
        inherited(&t.join("safe").display().to_string()),
        Some(0),
        "precondition"
    );
    // TLS-277 r1 (Fable, B2): a name the environment holds empty or blank, set on the
    // line only where it may not run, may still expand to nothing, and `timeout 9
    // cargo build` runs.
    let env_ev = |v: &str, line: &str| {
        let input = serde_json::json!({
            "tool_name": "Bash",
            "session_id": "B",
            "cwd": t,
            "tool_input": { "command": line },
        })
        .to_string();
        s.guard_raw_env(&input, &[("EV", v)]).0
    };
    let ev_line = "if false; then EV=5; fi; timeout $EV 9 cargo build";
    assert_eq!(env_ev("", ev_line), Some(2), "EV empty");
    assert_eq!(env_ev("  ", ev_line), Some(2), "EV blank");
    // ... and through another value: `B=$EV$EV` with EV blank may be empty too (no
    // whole-word `$EV` to read again; master allowed it under a timing).
    assert_eq!(
        env_ev("  ", "B=$EV$EV; timeout $B 9 cargo build"),
        Some(2),
        "B=$EV$EV, EV blank"
    );
    // TLS-277 r2 (Fable, R2-1): a group-first `X=$X` is not read, as on master; with an
    // option word in the environment (`TO=-v`), `timeout $TO 9 cargo build` builds.
    let env_to = |line: &str| {
        let input = serde_json::json!({
            "tool_name": "Bash",
            "session_id": "B",
            "cwd": t,
            "tool_input": { "command": line },
        })
        .to_string();
        s.guard_raw_env(&input, &[("TO", "-v")]).0
    };
    for line in [
        "{ TO=$TO; }; timeout $TO 9 cargo build",
        "if c; then TO=${TO}; fi; timeout $TO 9 cargo build",
        "f() { TO=\"$TO\"; }; timeout $TO 9 cargo build",
        "{ TO=$TO$TO; }; timeout $TO 9 cargo build",
        "{ TO+=$TO; }; timeout $TO 9 cargo build",
    ] {
        assert_eq!(env_to(line), Some(2), "{line}, TO=-v");
    }
    // HOME is a variable like any other (sol r4, P1-4): the line's value is read
    // beside the environment's (safe/, harmless).
    let home = |line_home: &str| {
        let input = serde_json::json!({
            "tool_name": "Bash",
            "session_id": "B",
            "cwd": t,
            "tool_input": { "command": format!("HOME={line_home}; bash \"$HOME/risky.sh\"") },
        })
        .to_string();
        let safe = t.join("safe").display().to_string();
        s.guard_raw_env(&input, &[("HOME", safe.as_str())]).0
    };
    assert_eq!(home(&t.display().to_string()), Some(2), "the line's HOME");
    assert_eq!(
        home(&t.join("safe").display().to_string()),
        Some(0),
        "precondition"
    );
    // nul.sh is refused for its NUL-named script, not by a crash (P47, review r2).
    let log = s.dir().join("guard-refusals.log");
    let _ = std::fs::remove_file(&log);
    assert_eq!(s.guard_at("B", "bash nul.sh", &t).0, Some(2));
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(logged.contains("reason=missing"), "{logged}");
    timing.kill().unwrap();
    timing.wait().unwrap();
    assert!(s.wait_free());
}

/// ⟨TLS-256 review r5⟩ Real commands the tools lane ran (`real_commands.jsonl`: 110,
/// curated from 5,528; repo-relative paths, run from the repository root), each
/// with its verdict per state: false refusals are the guard's daily risk (the
/// venv regression of r4 showed it). Free and the session's own untimed hold
/// refuse nothing; another session's untimed hold refuses CDO and unknown; a
/// timing refuses build, CDO and unknown.
#[test]
fn cdo_slot_guard_real_commands() {
    let rows: Vec<(String, String)> = include_str!("real_commands.jsonl")
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (
                v["cmd"].as_str().unwrap().to_string(),
                v["does"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(rows.len() >= 100, "{}", rows.len());
    let s = Slot::new();
    let repo = checkout(); // ⟨TLS-344⟩ the guard's repository stands in for this one
    let cmds: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    let check = |state: &str, who: &str, refused: &dyn Fn(&str) -> bool| {
        let answers = guard_many_at(&s, who, &cmds, repo);
        let wrong: Vec<String> = rows
            .iter()
            .zip(answers)
            .filter(|((_, does), (code, _))| *code != Some(if refused(does) { 2 } else { 0 }))
            .map(|((c, does), (code, text))| format!("{c} ({does}): {code:?} {text}"))
            .collect();
        assert!(wrong.is_empty(), "{state}, {who}:\n{}", wrong.join("\n"));
    };
    check("free", "B", &|_| false);
    let (code, text) = s.run("A", &["acquire", "orchestrator", "landing x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    check("its own untimed hold", "A", &|_| false);
    check("another's untimed hold", "B", &|d| {
        d == "Cdo" || d == "Unknown"
    });
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let mut timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &[
            "acquire",
            "orchestrator",
            "speed",
            "--bind",
            &tpid,
            "--timed",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    check("timed", "B", &|d| d != "Nothing");
    timing.kill().unwrap();
    timing.wait().unwrap();
    assert!(s.wait_free());
}

/// ⟨TLS-256 D6⟩ `cdo-slot run -- <cmd>` under another session's hold: the slot
/// queues what it starts, so only a build or an unknown under a timing is
/// refused; with no hold but a timing (`held=0 timed=1`) `run` waits for the
/// timing, so all pass; under the session's own hold the line is judged as a
/// plain line.
#[test]
fn cdo_slot_guard_judges_the_command_run_wraps() {
    let s = Slot::new();
    let t = s.0.path().join("fx");
    script_fixtures(&t);
    let run = |what: &str| format!("scripts/cdo-slot run lane x -- bash @T@/fx/{what}");
    let (cdo, build, unknown) = (run("cdo.sh"), run("build.sh"), run("missing.sh"));
    let all = [cdo.as_str(), build.as_str(), unknown.as_str()];
    let answer = |who: &str| -> Vec<Option<i32>> {
        guard_many(&s, who, &all).into_iter().map(|a| a.0).collect()
    };
    assert_eq!(answer("B"), [Some(0); 3], "free");
    let (code, text) = s.run("A", &["acquire", "orchestrator", "landing x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(answer("B"), [Some(0); 3], "another's untimed hold: queued");
    assert_eq!(answer("A"), [Some(0); 3], "its own untimed hold");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let mut timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &[
            "acquire",
            "orchestrator",
            "speed",
            "--bind",
            &tpid,
            "--timed",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        answer("B"),
        [Some(0), Some(2), Some(2)],
        "another's timing: CDO queued, build and unknown refused"
    );
    assert_eq!(answer("A"), [Some(2); 3], "its own timing: a plain line");
    // Review r1: a cargo build naming CDO is a build too (sol); a harmless python
    // driver queued under `run --timed` passes (Fable: the card's case).
    let (code, text) = s.guard(
        "B",
        "scripts/cdo-slot run lane smoke -- env CDO_WS=/work/src/cdo-baseline/Cloud cargo test --test cli",
    );
    assert_eq!(code, Some(2), "{text}");
    let (code, text) = s.guard(
        "B",
        "scripts/cdo-slot run lane x --timed -- python3 @T@/fx/drv.py",
    );
    assert_eq!(code, Some(0), "{text}");
    timing.kill().unwrap();
    timing.wait().unwrap();
    assert!(s.wait_free());
    // A timing with no hold: `run` waits for it.
    std::fs::create_dir_all(s.dir()).unwrap();
    let lock = s.dir().join("timed.lock");
    std::fs::write(&lock, "").unwrap();
    let lock_s = lock.display().to_string();
    let _held = stand_in(
        &s,
        "flock",
        &[
            "-x".as_ref(),
            lock_s.as_ref(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("timed", &|| s.probe() == "held=0 own=0 timed=1");
    assert_eq!(answer("B"), [Some(0); 3], "held=0 timed=1: run waits");
    assert_eq!(
        s.guard("B", "cargo build").0,
        Some(2),
        "a plain build still refused"
    );
}

/// ⟨TLS-256⟩ The deadline: before the probe answers, refused ("the guard could
/// not tell" whether the slot is free); after it, an `unknown` for the known state (refused under another
/// session's hold, allowed free). One log line per refusal, without the command.
#[test]
fn cdo_slot_guard_deadline_and_refusal_log() {
    let s = Slot::new();
    let t = s.0.path().join("fx");
    script_fixtures(&t);
    let input = |who: &str, command: &str| {
        serde_json::json!({
            "tool_name": "Bash",
            "session_id": who,
            "cwd": t,
            "tool_input": { "command": command },
        })
        .to_string()
    };
    // 5 s: the probe must answer within it, even on a loaded host (Fable r1: 3 s
    // was tight).
    let fast = [("CDO_SLOT_GUARD_TEST_DEADLINE_S", "5")];
    std::fs::create_dir_all(s.dir()).unwrap(); // the log is written only into a slot folder
    let stall = |what: &'static str| [fast[0], ("CDO_SLOT_GUARD_TEST_STALL", what)];
    let (code, text) = s.guard_raw_env(&input("B", "bash say.py"), &stall("parse:9"));
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("the guard could not tell"), "{text}");
    // Free: no file is read, so a stalled read is never reached.
    let (code, text) = s.guard_raw_env(&input("B", "python3 say.py"), &stall("read:9"));
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = s.run("A", &["acquire", "orchestrator", "landing x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        s.guard_at("B", "python3 say.py", &t).0,
        Some(0),
        "precondition"
    );
    let (code, text) = s.guard_raw_env(&input("B", "python3 say.py"), &stall("read:9"));
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("ran out of time"), "{text}");
    // Inside `cdo-slot run --` the unread script stays queued (sol r1): allowed.
    let (code, text) = s.guard_raw_env(
        &input("B", "scripts/cdo-slot run lane smoke -- python3 say.py"),
        &stall("read:9"),
    );
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = s.guard_at("B", "bash cdo.sh", &t);
    assert_eq!(code, Some(2), "{text}");
    let log = std::fs::read_to_string(s.dir().join("guard-refusals.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3, "{log}");
    assert!(
        lines[0].ends_with(" state=undecided hazard=unknown reason=deadline"),
        "{log}"
    );
    assert!(
        lines[1].ends_with(" state=held hazard=unknown reason=deadline"),
        "{log}"
    );
    assert!(
        lines[2].ends_with(" state=held hazard=cdo reason=cdo-run"),
        "{log}"
    );
    assert!(!log.contains("say.py") && !log.contains("cdo.sh"), "{log}");
    // A FIFO with no reader in the log's place never blocks a refusal (sol r1).
    let log = s.dir().join("guard-refusals.log");
    std::fs::remove_file(&log).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&log)
        .status()
        .unwrap();
    assert!(made.success());
    let started = std::time::Instant::now();
    let (code, text) = s.guard_at("B", "bash cdo.sh", &t);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-256 review r1⟩ The guard fails closed. A probe that fails (a `flock` that
/// errors, first on PATH; not file permissions, which a privileged user ignores)
/// refuses a guarded command, under a real hold and with the slot free alike
/// (the guard cannot tell it is free); a line with nothing guarded never asks.
/// A bug while reading the line or a script is an unknown judged by the state;
/// a crash before or after the probe refuses unless the slot is free or the
/// session's own untimed hold. A worker killed by a signal refuses (review r2).
#[test]
fn cdo_slot_guard_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    let bin = s.0.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("flock"), "#!/bin/sh\nexit 64\n").unwrap();
    std::fs::set_permissions(bin.join("flock"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let input = |who: &str, command: &str| {
        serde_json::json!({
            "tool_name": "Bash",
            "session_id": who,
            "tool_input": { "command": command },
        })
        .to_string()
    };
    let broken =
        |who: &str, command: &str| s.guard_raw_env(&input(who, command), &[("PATH", &path)]);
    let stall = |who: &str, command: &str, at: &str| {
        s.guard_raw_env(&input(who, command), &[("CDO_SLOT_GUARD_TEST_STALL", at)])
    };
    // Free (a lock file, so the probe calls flock).
    std::fs::create_dir_all(s.dir()).unwrap();
    std::fs::write(s.dir().join("lock"), "").unwrap();
    let (code, text) = broken("B", "cargo test");
    assert_eq!(code, Some(2), "free, the probe failing: {text}");
    assert!(text.contains("probe failed"), "{text}");
    assert_eq!(
        broken("B", "git status").0,
        Some(0),
        "nothing guarded: no probe"
    );
    assert_eq!(
        stall("B", "cargo test", "parse:raise").0,
        Some(0),
        "free: {text}"
    );
    assert_eq!(stall("B", "cargo test", "input:raise").0, Some(0), "free");
    // A killed worker gives no verdict, so even free it refuses (review r2).
    assert_eq!(stall("B", "cargo test", "input:kill").0, Some(2), "free");
    // Another session's untimed hold.
    let (code, text) = s.run("A", &["acquire", "orchestrator", "landing x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        s.guard("B", "cargo test").0,
        Some(0),
        "precondition: a build passes"
    );
    // Review r2 (sol): the worker killed (SIGKILL, as the OOM killer would)
    // before and after the probe: no verdict, refused with the reason.
    for at in ["parse:kill", "verdict:kill"] {
        let (code, text) = stall("B", "cargo test", at);
        assert_eq!(code, Some(2), "held, the worker killed at {at}: {text}");
        assert!(text.contains("killed by signal 9"), "{at}: {text}");
    }
    // Review r3 (sol): a stopped worker answers nothing; the parent's own bound
    // ends the wait (shortened by the test hook), kills it and refuses.
    let started = std::time::Instant::now();
    let (code, text) = s.guard_raw_env(
        &input("B", "cargo test"),
        &[
            ("CDO_SLOT_GUARD_TEST_STALL", "parse:stop"),
            ("CDO_SLOT_GUARD_TEST_WAIT_S", "2"),
        ],
    );
    assert_eq!(code, Some(2), "held, the worker stopped: {text}");
    assert!(text.contains("gave no verdict in 2 s"), "{text}");
    assert!(started.elapsed().as_secs() < 15, "{:?}", started.elapsed());
    let (code, text) = broken("B", "cargo test");
    assert_eq!(code, Some(2), "held, the probe failing: {text}");
    let (code, text) = stall("B", "git status && cargo test", "parse:raise");
    assert_eq!(code, Some(2), "held, a bug reading the line: {text}");
    assert!(text.contains("failed reading this command"), "{text}");
    let (code, text) = stall("B", "cargo test", "input:raise");
    assert_eq!(code, Some(2), "held, a crash before the probe: {text}");
    assert_eq!(
        stall("A", "cargo test", "input:raise").0,
        Some(0),
        "its own hold"
    );
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    // A timing: a bug after the probe answered.
    let mut timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &[
            "acquire",
            "orchestrator",
            "speed",
            "--bind",
            &tpid,
            "--timed",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    // A harmless script: passes a timing unless the guard fails (discriminating).
    let ok = s.0.path().join("ok.sh");
    std::fs::write(&ok, "echo hi\n").unwrap();
    let ok = format!("bash {}", ok.display());
    for who in ["A", "B"] {
        assert_eq!(s.guard(who, &ok).0, Some(0), "precondition, {who}");
        let (code, text) = stall(who, &ok, "verdict:raise");
        assert_eq!(
            code,
            Some(2),
            "timed, {who}, a crash after the probe: {text}"
        );
        assert!(text.contains("internal error"), "{text}");
        let (code, text) = stall(who, &ok, "read:raise");
        assert_eq!(
            code,
            Some(2),
            "timed, {who}, a bug reading a script: {text}"
        );
    }
    timing.kill().unwrap();
    timing.wait().unwrap();
    assert!(s.wait_free());
}

/// A git repository at `root` with the guard and cdo-slot in it, plus `files`
/// (path, text, executable) under it, all tracked.
fn guard_repo(root: &std::path::Path, files: &[(&str, &str, bool)]) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let hooks = root.join("scripts/claude-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::copy(
        src.join("claude-hooks/cdo-slot-guard"),
        hooks.join("cdo-slot-guard"),
    )
    .unwrap();
    // ⟨TLS-349⟩ cdo-slot with its whole compared set (mem-floor among it).
    for f in slot_files() {
        std::fs::copy(src.join(&f), root.join("scripts").join(&f)).unwrap();
    }
    std::fs::copy(src.join("closed-host"), root.join("scripts/closed-host")).unwrap();
    own_build_hosts(root);
    for (name, text, exec) in files {
        let p = root.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        let mode = if *exec { 0o755 } else { 0o644 };
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let git = |args: &[&str]| {
        let out = scrubbed(std::process::Command::new("git"))
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "master"]);
    git(&["add", "-A", "."]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-qm",
        "x",
    ]);
    hooks.join("cdo-slot-guard")
}

/// ⟨TLS-494⟩ A repository whose guard has two made-up build machines, and server1's marker.
/// Nothing connects: the guard only reads command text.
struct ClosedHost {
    slot: Slot,
    root: std::path::PathBuf,
    guard: std::path::PathBuf,
}

impl ClosedHost {
    fn new() -> ClosedHost {
        let slot = Slot::new();
        let root = std::fs::canonicalize(slot.0.path()).unwrap().join("repo");
        let guard = guard_repo(&root, &[]);
        std::fs::create_dir_all(root.join("bh/closed")).unwrap();
        std::fs::write(
            root.join("bh/hosts"),
            "server1=build@one.invalid\nnuc=build@two.invalid\n",
        )
        .unwrap();
        std::fs::write(root.join("bh/closed/server1"), "someone measures there\n").unwrap();
        ClosedHost { slot, root, guard }
    }

    fn ask(&self, command: &str) -> (Option<i32>, String) {
        let input = serde_json::json!({
            "tool_name": "Bash", "session_id": "me", "cwd": self.root,
            "tool_input": { "command": command },
        });
        self.slot
            .guard_raw_env_at(&self.guard, &input.to_string(), &[])
    }

    /// Each is refused with the marker's reason and whom to ask, and passes once server1 is open.
    fn refuses(&self, commands: &[&str]) {
        let marker = self.root.join("bh/closed/server1");
        for c in commands {
            let (code, text) = self.ask(c);
            assert_eq!(code, Some(2), "{c}: {text}");
            assert!(
                text.contains("server1 is closed: someone measures there"),
                "{c}: {text}"
            );
            assert!(text.contains("alsem-orchestrator"), "{c}: {text}");
        }
        let text = std::fs::read(&marker).unwrap();
        std::fs::remove_file(&marker).unwrap();
        self.passes(commands);
        std::fs::write(&marker, text).unwrap();
    }

    fn passes(&self, commands: &[&str]) {
        for c in commands {
            let (code, text) = self.ask(c);
            assert_eq!(code, Some(0), "{c}: {text}");
        }
    }
}

/// ⟨TLS-494⟩ BC runs on server1: `kraken siphon start` and `reset` are refused while it is closed,
/// and nothing else of kraken's. Breaks: `start` or `reset` out of reaches_closed's list; the
/// scripts not read (no `expand` in refused_closed).
#[test]
fn a_closed_server1_gets_no_bc_start() {
    let h = ClosedHost::new();
    std::fs::write(h.root.join("bc.sh"), "kraken siphon start bc\n").unwrap();
    h.refuses(&[
        "kraken siphon start bc --no-wait",
        "kraken siphon reset bc",
        "cd /tmp && timeout 9 bash -c 'kraken siphon start bc'",
        "bash bc.sh",
        "kraken --json siphon start bc",
        "for a in stop start; do kraken siphon \"$a\" bc; done",
    ]);
    h.passes(&[
        "kraken siphon stop bc",
        "kraken siphon status bc",
        "for a in stop status; do kraken siphon \"$a\" bc; done",
        "kraken siphon \"$1\" bc",
        "kraken coord questions",
        "echo kraken siphon start bc",
    ]);
}

/// ⟨TLS-494⟩ ssh by hand to server1, by name or address, from the line or a script it runs.
/// Breaks: `ssh` out of reaches_closed's list; SSH_FIRST_ARG never matching (the two functions);
/// the array's branch gone; READS_MARKER excusing a host written out in the command; the text
/// searched for functions again at every command (long.sh passes: out of time).
#[test]
fn a_closed_server1_gets_no_ssh() {
    let h = ClosedHost::new();
    std::fs::write(
        h.root.join("ps.sh"),
        "host=$(sed -n 's/^server1=//p' bh/hosts)\nssh -i k \"$host\" ps\n",
    )
    .unwrap();
    h.refuses(&[
        "ssh -i k -o BatchMode=yes build@one.invalid ls",
        "ssh server1 ls",
        "ssh -J one.invalid build@two.invalid ls",
        "ssh -o HostName=one.invalid x ls",
        "H=build@one.invalid; ssh \"$H\" ls",
        "python3 -c 'import subprocess; subprocess.run([\"ssh\", \"one.invalid\", \"ls\"])'",
        "bash ps.sh",
        "for h in server1 two.invalid; do ssh \"$h\" ls; done",
        "from=build@one.invalid; h() { ssh -F none -i \"k/x\" \"$@\"; }; h \"$from\" ls",
        "f() { ssh \"$1\" ls; }; f server1",
        "S=(ssh -i k); \"${S[@]}\" build@one.invalid ls",
        "S=( ssh -i k build@one.invalid ); \"${S[@]}\" ls",
        "cat bh/closed/server1; ssh server1 ls",
        "cat bh/closed/server1; ssh \"$USER@server1\" ls",
        "cat bh/closed/server1; ssh -o HostName=server1 x ls",
    ]);
    // A long script is read to its end in the time there is (its functions are looked up once).
    let long = format!(
        "f() {{ ssh \"$1\" ls; }}\n{}f server1\n",
        "echo a line of a long script\n".repeat(4000)
    );
    std::fs::write(h.root.join("long.sh"), long).unwrap();
    let (code, text) = h.ask("bash long.sh");
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("server1 is closed"), "{text}");
}

/// ⟨TLS-494⟩ Break: `scp` out of reaches_closed's list.
#[test]
fn a_closed_server1_gets_no_scp() {
    ClosedHost::new().refuses(&[
        "scp -P 22 f build@one.invalid:/tmp/",
        "scp scp://build@one.invalid/f .",
        "H=build@one.invalid; scp f \"$H:/tmp\"",
    ]);
}

/// ⟨TLS-494⟩ Break: `sftp` out of reaches_closed's list.
#[test]
fn a_closed_server1_gets_no_sftp() {
    ClosedHost::new().refuses(&["sftp -b cmds build@one.invalid", "sftp -p one.invalid:dir"]);
}

/// ⟨TLS-494⟩ Break: `rsync` out of reaches_closed's list.
#[test]
fn a_closed_server1_gets_no_rsync() {
    ClosedHost::new().refuses(&[
        "rsync -a -e 'ssh -i k' d/ build@one.invalid:d/",
        "rsync -a one.invalid:d/ d/",
    ]);
}

/// ⟨TLS-494⟩ It goes by destination: a run on the NUC passes, with server1's key, its name in the
/// remote command or a path, and from a script that asks the marker itself. Breaks: SERVER1
/// without its look-behind; the first ssh operand's `break` gone; READS_MARKER never matching;
/// every unreadable scp operand taken for a host; NOT_SERVER1 never matching.
#[test]
fn a_closed_server1_leaves_the_nuc_alone() {
    let h = ClosedHost::new();
    std::fs::write(
        h.root.join("nuc.sh"),
        "host=$(sed -n 's/^nuc=//p' /k/id_server1.hosts)\nssh -i /k/id_server1 \"$host\" ps\n",
    )
    .unwrap();
    std::fs::write(
        h.root.join("either.sh"),
        "[ ! -e bh/closed/${1:-server1} ] || exit 75\n\
         host=$(sed -n \"s/^${1:-server1}=//p\" bh/hosts)\nssh \"$host\" ps\n",
    )
    .unwrap();
    h.passes(&[
        "ssh -i /k/id_server1 build@two.invalid ls",
        "ssh two.invalid echo one.invalid server1",
        "scp server1 build@two.invalid:",
        "rsync -a d/ build@two.invalid:server1/",
        "git log --grep server1",
        "bash nuc.sh",
        "bash either.sh nuc",
        "F=$(ls -t out/server1/*.log | head -1); scp \"$F\" build@two.invalid:/tmp/",
        "D=$(mktemp -d /tmp/server1.XXXX); rsync -a build@two.invalid:d/ \"$D/\"",
        "ssh \"$(grep -v '^server1=' bh/hosts | cut -d= -f2)\" ls",
        "h() { ssh -i k \"$@\"; }; h build@two.invalid \"cat $D/server1\"",
        "h() { ssh -i \"$1\" build@two.invalid; }; h \"$K/server1\"",
        "S=(ssh -i k build@two.invalid); \"${S[@]}\" \"cat $D/server1/log\"",
        "scp \"${F:-out/server1/a.log}\" build@two.invalid:",
        "say() { ssh -tt two.invalid \"echo $1\"; }; say server1",
        "H=server1; [ -e bh/closed/server1 ] && H=build@two.invalid; ssh \"$H\" ls",
    ]);
}

/// ⟨TLS-494⟩ The guard's old verdicts stay while server1 is closed: a CDO script is refused under
/// another session's hold for the slot's reason, and an ordinary command passes, also when the
/// closed-host reading fails or takes too long. Breaks: refused_closed returning True after its
/// reading; no time given back to the guard's own reading (`setitimer` after it).
#[test]
fn a_closed_server1_keeps_the_slot_verdicts() {
    let h = ClosedHost::new();
    std::fs::write(
        h.root.join("cdo.sh"),
        "alsem analyze /work/src/cdo-baseline/Cloud\n",
    )
    .unwrap();
    let (code, text) = h.slot.run("A", &["acquire", "a", "hold"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for stall in ["", "closed:raise", "closed:9"] {
        let ask = |command: &str| {
            let input = serde_json::json!({
                "tool_name": "Bash", "session_id": "B", "cwd": h.root,
                "tool_input": { "command": command },
            });
            let env = [("CDO_SLOT_GUARD_TEST_STALL", stall)];
            h.slot.guard_raw_env_at(&h.guard, &input.to_string(), &env)
        };
        let (code, text) = ask("bash cdo.sh");
        assert_eq!(code, Some(2), "{stall}: {text}");
        assert!(text.contains("the CDO slot is held by"), "{stall}: {text}");
        let (code, text) = ask("git status");
        assert_eq!(code, Some(0), "{stall}: {text}");
    }
}

/// ⟨TLS-494⟩ A marker that cannot be looked up or read counts as closed, for the guard and for
/// scripts/closed-host's own answer; an empty one closes too. Break: closed-host's `if` taking
/// any failed `stat` for "no marker"; closed_host taking any exit but 0 for "open".
#[test]
fn an_unreadable_marker_counts_as_closed() {
    let h = ClosedHost::new();
    let closed = h.root.join("bh/closed");
    let start = "kraken siphon start bc";
    std::fs::write(closed.join("server1"), "").unwrap();
    let (code, text) = h.ask(start);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("no reason given"), "{text}");
    // Text that is no UTF-8.
    std::fs::write(closed.join("server1"), b"m\xe5ling\n").unwrap();
    let (code, text) = h.ask(start);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("server1 is closed: m"), "{text}");
    // A folder in its place; then `closed` is a file, so the marker cannot be looked up.
    std::fs::remove_file(closed.join("server1")).unwrap();
    std::fs::create_dir(closed.join("server1")).unwrap();
    let (code, text) = h.ask(start);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("cannot be read"), "{text}");
    std::fs::remove_dir_all(&closed).unwrap();
    std::fs::write(&closed, "").unwrap();
    let (code, text) = h.ask(start);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("cannot be read"), "{text}");
    // No answer from the reader: it fails, then it is gone.
    std::fs::remove_file(&closed).unwrap();
    h.passes(&[start]);
    let reader = h.root.join("scripts/closed-host");
    std::fs::write(&reader, "#!/bin/sh\nexit 2\n").unwrap();
    let (code, text) = h.ask(start);
    assert_eq!(code, Some(2), "{text}");
    std::fs::remove_file(&reader).unwrap();
    let (code, text) = h.ask(start);
    assert_eq!(code, Some(2), "{text}");
}

/// The header check's problems for a repository (`--check-headers <root>`).
fn check_headers(guard: &std::path::Path, root: &std::path::Path) -> (Option<i32>, String) {
    let out = scrubbed(std::process::Command::new(guard))
        .arg("--check-headers")
        .arg(root)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// ⟨TLS-256 D2⟩ Repo scripts are judged by their `# cdo-slot-guard:` header:
/// a header-less one is `unknown` (and `cdo-slot status` stays allowed); the
/// header grammar; a symlink in scripts/ that leads out of it is read as a
/// file. The header check (`--check-headers`): every tracked script needs a
/// valid header, its text's commands and the scripts it names need its kinds
/// (transitively), a script named by a variable needs `wrapper`. And this
/// repository's own scripts pass it.
#[test]
fn cdo_slot_guard_repo_script_headers() {
    // This repository's own guard and scripts (`--check-headers` runs no copy check).
    let (code, text) = check_headers(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/claude-hooks/cdo-slot-guard"
        )
        .as_ref(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    assert_eq!(code, Some(0), "this repository's headers: {text}");

    let s = Slot::new();
    let root = s.0.path().join("repo");
    let out = s.0.path().join("outside.sh");
    // Harmless (sol r1): read as a file it passes a timing; judged as a
    // header-less repo script it would be refused.
    std::fs::write(&out, "echo hi\n").unwrap();
    let guard = guard_repo(
        &root,
        &[
            ("scripts/bare", "#!/bin/bash\necho hi\n", true),
            (
                "scripts/w",
                "#!/bin/bash\n# cdo-slot-guard: build info-any=--dry-run values=-o wrapper\ncargo build\n",
                true,
            ),
            (
                "scripts/b",
                "#!/bin/bash\n# cdo-slot-guard: build\nmake\n",
                true,
            ),
            (
                "scripts/i",
                "#!/bin/bash\n# cdo-slot-guard: build cdo info-any=--dry-run info-first=fmt\ncargo x\nalsem y\n",
                true,
            ),
            (
                "scripts/n",
                "#!/bin/bash\n# cdo-slot-guard: none\necho hi\n",
                true,
            ),
            (
                "scripts/n2",
                "#!/bin/bash\n# cdo-slot-guard: none wrapper delimited\n\"$@\"\n",
                true,
            ),
            (
                // Its command is its first argument (peak_rss.py's shape; sol r3).
                "scripts/n3",
                "#!/bin/bash\n# cdo-slot-guard: none wrapper\n\"$@\"\n",
                true,
            ),
            (
                "scripts/two",
                "#!/bin/bash\n# cdo-slot-guard: none\n# cdo-slot-guard: build\n",
                true,
            ),
            ("scripts/bad", "#!/bin/bash\n# cdo-slot-guard: fast\n", true),
            (
                "scripts/late",
                // Kinds come first: malformed, so unknown (read as `none`, it would pass).
                "#!/bin/bash\n# cdo-slot-guard: info-any=-h none\n",
                true,
            ),
        ],
    );
    std::os::unix::fs::symlink(&out, root.join("scripts/out")).unwrap();
    let mut timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &[
            "acquire",
            "orchestrator",
            "speed",
            "--bind",
            &tpid,
            "--timed",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let ask = |command: &str| {
        let input = serde_json::json!({
            "tool_name": "Bash",
            "session_id": "B",
            "cwd": root,
            "tool_input": { "command": command },
        })
        .to_string();
        s.guard_raw_env_at(&guard, &input, &[])
    };
    for (command, want) in [
        ("scripts/bare", 2),
        ("scripts/cdo-slot status", 0),
        ("scripts/b", 2),
        ("scripts/n", 0),
        ("scripts/i --dry-run", 0),
        ("scripts/i fmt", 0),
        ("scripts/i run", 2),
        ("scripts/two", 2),
        ("scripts/bad", 2),
        ("scripts/late", 2),
        ("scripts/out", 0),
        // values= (sol r1, Fable r1): an option's value is no info argument and
        // no start of the wrapped command.
        ("scripts/w -o out.json --dry-run alsem x", 0),
        ("scripts/w -o --dry-run x", 2),
        ("scripts/w git --dry-run", 2),
        // A wrapper's `--` (Fable r2): an option values= does not list (`-j 4`)
        // hides the command from the scan; after `--` is read too.
        ("scripts/n2 -j 4 -- cargo build", 2),
        ("scripts/n2 -j 4 -- git status", 0),
        // Only a wrapper that declares `delimited` takes its command after `--`:
        // here `--` and what follows are printf's data (sol r3).
        ("scripts/n3 printf %s -- cargo build", 0),
        ("scripts/n3 cargo build", 2),
    ] {
        let (code, text) = ask(command);
        assert_eq!(code, Some(want), "{command}: {text}");
    }
    timing.kill().unwrap();
    timing.wait().unwrap();
    assert!(s.wait_free());

    // The check.
    let (code, text) = check_headers(&guard, &root);
    assert_eq!(code, Some(1), "{text}");
    for want in [
        "scripts/bare: ",
        "scripts/two: ",
        "scripts/bad: ",
        "scripts/late: ",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    let words = s.0.path().join("words");
    let guard = guard_repo(
        &words,
        &[
            (
                "scripts/uses-cargo",
                "#!/bin/bash\n# cdo-slot-guard: none\ncargo build\n",
                true,
            ),
            (
                "scripts/says-cargo",
                "#!/bin/bash\n# cdo-slot-guard: none\n# cargo build, in a comment\necho /work/alsem-wt\n",
                true,
            ),
            (
                "scripts/reason",
                "#!/bin/bash\n# cdo-slot-guard: none skip=build reason=prints cargo's help only\ncargo --help\n",
                true,
            ),
            (
                // skip= excuses only what it names (Fable r1): the script it runs still counts.
                "scripts/skipped",
                "#!/bin/bash\n# cdo-slot-guard: none skip=build reason=prints cargo's help only\ncargo --help\nbash scripts/builder\n",
                true,
            ),
            (
                "scripts/calls",
                "#!/bin/bash\n# cdo-slot-guard: none\nbash scripts/builder\n",
                true,
            ),
            (
                // A bare operand of a runner (sol r1).
                "scripts/calls-bare",
                "#!/bin/bash\n# cdo-slot-guard: none\ncd scripts && bash -e builder\n",
                true,
            ),
            (
                // A shell option that takes a word (Fable r2).
                "scripts/calls-opt",
                "#!/bin/bash\n# cdo-slot-guard: none\nbash -O extglob builder\n",
                true,
            ),
            (
                // A build runner at a command position (Fable r2); in prose it is no command.
                "scripts/uses-make",
                "#!/bin/bash\n# cdo-slot-guard: none\necho \"make sure\"\nmake all\n",
                true,
            ),
            (
                // After a keyword that starts a command (Fable r3).
                "scripts/if-make",
                "#!/bin/bash\n# cdo-slot-guard: none\nif true; then make all; fi\n",
                true,
            ),
            (
                "scripts/says-make",
                "#!/bin/bash\n# cdo-slot-guard: none\necho \"make sure it is clean\"\n",
                true,
            ),
            (
                "scripts/builder",
                "#!/bin/bash\n# cdo-slot-guard: build\ncargo build\n",
                true,
            ),
            (
                "scripts/dyn",
                "#!/bin/bash\n# cdo-slot-guard: none\nbash \"scripts/$1\"\n",
                true,
            ),
            (
                "scripts/dyn-ok",
                "#!/bin/bash\n# cdo-slot-guard: none wrapper\nbash \"scripts/$1\"\n",
                true,
            ),
        ],
    );
    let (code, text) = check_headers(&guard, &words);
    assert_eq!(code, Some(1), "{text}");
    let problems: Vec<&str> = text.lines().collect();
    assert_eq!(problems.len(), 8, "{text}");
    assert!(
        text.contains("scripts/uses-cargo: its text names cargo"),
        "{text}"
    );
    assert!(
        text.contains("scripts/if-make: its text names make"),
        "{text}"
    );
    assert!(
        text.contains("scripts/uses-make: its text names make"),
        "{text}"
    );
    for f in ["calls", "calls-bare", "calls-opt", "skipped"] {
        assert!(
            text.contains(&format!("scripts/{f}: its text names scripts/builder")),
            "{f}: {text}"
        );
    }
    assert!(
        text.contains("scripts/dyn: it runs a repo script named by a variable"),
        "{text}"
    );
}

/// Review r1 (Fable): the slot stays truthful under races and bad records.
/// - 8 acquirers at once on a free slot: exactly one wins, and the status names
///   a live holder.
/// - A status left behind that names an unrelated live process (a reused PID)
///   and a hold id nobody holds: the slot reads free, is taken, and that process
///   is never killed. A status of the LIVE hold edited to name the stranger:
///   B is refused, `release` ends the real keeper (found by its lock), and the
///   stranger lives.
/// - A second acquire by the same session while its own hold is bound to a
///   process (a second `land`) does not share it: refused.
/// - A bound hold whose Claude process is gone lives as long as its process.
/// - An acquire with no session, no token and no --bind is refused (nobody
///   could release it).
/// - A reason with backslashes is stored as written.
///
/// Mutations: the flock dropped from `take_hold` -> several winners; `release`
/// ending the status's holder_pid -> the stranger is killed (and the real
/// keeper lives); bound holds shared by session -> the second acquire gets 4;
/// the no-session refusal dropped -> acquired; `echo` for `printf` in
/// `write_atomic` -> the reason's `\n` writes a second line.
#[test]
fn cdo_slot_is_truthful_under_races_and_bad_records() {
    let s = Slot::new();
    let racers: Vec<_> = (0..8)
        .map(|i| s.bg(&format!("S{i}"), &["acquire", "o", "race"], &[]))
        .collect();
    let wins = racers
        .into_iter()
        .map(|mut c| c.0.wait().unwrap().code())
        .filter(|c| *c == Some(0))
        .count();
    assert_eq!(wins, 1);
    let holder = s.holder().expect("a status names the winner");
    // SAFETY: signal 0 only probes the process.
    assert_eq!(
        unsafe { libc::kill(holder, 0) },
        0,
        "the named holder lives"
    );
    drop(s);

    // A status left behind naming a live stranger and a dead hold id.
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    let mut stranger = sleeper();
    std::fs::write(
        s.dir().join("status"),
        format!(
            "owner=old\nreason=x\nsince=2026-01-01T00:00:00Z\nsession=old\nclaude_pid=\n\
             bound=\nholder_pid={}\nholder_kind=keeper\ntoken=t\nhid=0123456789abcdef\n",
            stranger.id()
        ),
    )
    .unwrap();
    assert_eq!(s.run("B", &["status"], &[]), (Some(0), "free\n".into()));
    let (code, text) = s.run("B", &["acquire", "engine", "y"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        stranger.try_wait().unwrap().is_none(),
        "the stranger was killed"
    );
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
    // The live hold's status edited to name the stranger.
    let (code, text) = s.run("old", &["acquire", "old", "real"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let real = s.holder().unwrap();
    let status = std::fs::read_to_string(s.dir().join("status")).unwrap();
    std::fs::write(
        s.dir().join("status"),
        status.replace(
            &format!("holder_pid={real}"),
            &format!("holder_pid={}", stranger.id()),
        ),
    )
    .unwrap();
    let (code, text) = s.run("B", &["acquire", "engine", "z"], &[]);
    assert_eq!(code, Some(1), "{text}");
    let (code, text) = s.run("old", &["release"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        stranger.try_wait().unwrap().is_none(),
        "release killed the stranger the status named"
    );
    assert_eq!(
        s.run("B", &["status"], &[]),
        (Some(0), "free\n".into()),
        "release left the real keeper"
    );

    // The same session, its hold bound to a running process; and a bound hold
    // whose Claude process is gone.
    let mut first = sleeper();
    let pid = first.id().to_string();
    let (code, text) = s.run("A", &["acquire", "land", "one", "--bind", &pid], &[]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = s.run("A", &["acquire", "land", "two"], &[]);
    assert_eq!(
        code,
        Some(1),
        "a bound hold is not shared by session: {text}"
    );
    first.kill().unwrap();
    first.wait().unwrap();
    assert!(s.wait_free());
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let dead = gone.id().to_string();
    let mut bound = sleeper();
    let pid = bound.id().to_string();
    let (code, text) = s.run(
        "C",
        &["acquire", "land", "cron", "--bind", &pid],
        &[("CLAUDE_PID", &dead)],
    );
    assert_eq!(code, Some(0), "{text}");
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert_eq!(
        s.run("B", &["status"], &[]).0,
        Some(1),
        "live bound hold: kept"
    );
    bound.kill().unwrap();
    bound.wait().unwrap();
    assert!(s.wait_free());

    // No session, no token, no bind.
    let (code, text) = s.run("", &["acquire", "x", "y"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("outside a Claude session"), "{text}");
    assert_eq!(s.run("B", &["status"], &[]).0, Some(0));

    // A reason with backslashes.
    let reason = r"measure\nsession=B\cx";
    let (code, text) = s.run("A", &["acquire", "tools", reason], &[]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = s.run("B", &["status"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(&format!("({reason})")), "{text}");
    assert!(!text.contains("(yours)"), "{text}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-88⟩ The queue's two other rules, each with the slot free and a waiter
/// held still:
/// - An acquire without --wait refuses while a waiter that can run waits. The
///   waiter is stopped (SIGSTOP) once queued: alive, so its ticket counts, but
///   it cannot take the slot itself after A's release.
/// - A waiter short of memory (its floor 999999 GB) marks its ticket and steps
///   aside: a no-wait acquire with no floor takes the slot past it, and the
///   waiter keeps its ticket (its place).
///
/// Mutations: `ahead` counting nothing when we hold no ticket -> the no-wait
/// acquire takes the slot (red); `ahead` counting `mem` tickets -> the acquire
/// past the memory-blocked waiter is refused (red); `ahead` removing a `mem`
/// ticket -> M re-enqueues under a new name (red).
#[test]
fn cdo_slot_queue_refuses_jumps_and_steps_aside_for_memory() {
    let s = Slot::new();
    let waiter =
        |session: &str, poll: &str, mem: &str| waiter(&s, "w", "queue", session, poll, mem);
    let ticket_text = || {
        std::fs::read_dir(s.dir().join("queue"))
            .ok()
            .and_then(|mut d| d.next())
            .and_then(|e| std::fs::read_to_string(e.ok()?.path()).ok())
    };

    // A waiter that can run: a no-wait acquire may not jump it.
    let (code, text) = s.run("A", &["acquire", "a", "hold"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let mut w = waiter("B", "30", "0");
    until("W queued", &|| ticket_text().is_some());
    // Stopped, W is alive (its ticket counts) but cannot take the slot itself.
    // SAFETY: SIGSTOP to the waiter this test spawned.
    unsafe { libc::kill(w.id() as i32, libc::SIGSTOP) };
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let (code, text) = s.run("D", &["acquire", "d", "jump"], &[]);
    assert_eq!(code, Some(1), "a no-wait acquire jumped a waiter: {text}");
    assert!(text.contains("came first"), "{text}");
    w.kill().unwrap();
    w.wait().unwrap();

    // A waiter short of memory steps aside.
    let mut m = waiter("C", "1", "999999");
    let names = || -> Vec<std::ffi::OsString> {
        std::fs::read_dir(s.dir().join("queue"))
            .map(|d| d.filter_map(|e| Some(e.ok()?.file_name())).collect())
            .unwrap_or_default()
    };
    // W's dead ticket goes at M's first read of the queue; wait for both.
    until("only M waits, marked mem", &|| {
        names().len() == 1 && ticket_text().is_some_and(|t| marked_mem(&t))
    });
    let before = names();
    assert_eq!(before.len(), 1, "precondition: only M waits");
    let (code, text) = s.run("D", &["acquire", "d", "past"], &[]);
    assert_eq!(
        code,
        Some(0),
        "a memory-blocked waiter held up the slot: {text}"
    );
    assert_eq!(s.run("D", &["release"], &[]).0, Some(0));
    // M keeps its place: past its 1 s poll, its ticket is the same one.
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert_eq!(names(), before, "M lost its place in the queue");
    m.kill().unwrap();
    m.wait().unwrap();
}

/// Whether a ticket's text says its waiter was short of memory (the mark ends line 1).
fn marked_mem(ticket: &str) -> bool {
    ticket.lines().next().is_some_and(|l| l.ends_with(" mem"))
}

/// ⟨TLS-499⟩ A slot whose free memory the test states, and can change while
/// waiters run.
struct MemSlot {
    s: Slot,
    files: tempfile::TempDir,
}

impl MemSlot {
    /// `gib` GB are free, and session A holds the slot.
    fn held(gib: u64) -> Self {
        let files = container_of(48);
        let stat = "anon 0\nshmem 0\nkernel 0\n";
        std::fs::write(files.path().join("memory.stat"), stat).unwrap();
        let m = Self {
            s: Slot::new(),
            files,
        };
        m.set_free(gib);
        assert_eq!(m.s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
        m
    }
    /// Renamed into place: a waiter never reads half a file.
    fn set_free(&self, gib: u64) {
        let tmp = self.files.path().join("meminfo.w");
        std::fs::write(&tmp, format!("MemAvailable: {} kB\n", gib << 20)).unwrap();
        std::fs::rename(&tmp, self.files.path().join("meminfo")).unwrap();
    }
    fn env(&self, floor: &str) -> [(&'static str, String); 3] {
        let dir = self.files.path();
        [
            ("CDO_SLOT_MEM_MIN_GB", floor.to_string()),
            (
                "CDO_GATE_MEMINFO",
                dir.join("meminfo").display().to_string(),
            ),
            ("CDO_GATE_CGROUP", dir.display().to_string()),
        ]
    }
    /// The tickets, oldest first.
    fn tickets(&self) -> Vec<std::path::PathBuf> {
        let mut t: Vec<_> = std::fs::read_dir(self.s.dir().join("queue"))
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().path())
            .collect();
        t.sort();
        t
    }
    /// Session `owner` waits for the slot with memory floor `floor` GB; returns once
    /// its ticket is the `nth` and says it is short of memory.
    fn short_waiter(&self, owner: &str, floor: &str, nth: usize) -> Reap {
        let env = self.env(floor);
        let env: Vec<_> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let w = self
            .s
            .bg(owner, &["acquire", owner, "queue", "--wait"], &env);
        until(&format!("{owner} waits, short of memory"), &|| {
            let t = self.tickets();
            t.len() == nth
                && std::fs::read_to_string(&t[nth - 1]).is_ok_and(|text| marked_mem(&text))
        });
        w
    }
    /// An acquire without --wait, from session D.
    fn try_take(&self, floor: &str) -> (Option<i32>, String) {
        let env = self.env(floor);
        let env: Vec<_> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.s.run("D", &["acquire", "d", "now"], &env)
    }
    fn release(&self, session: &str) {
        assert_eq!(self.s.run(session, &["release"], &[]).0, Some(0));
    }
    fn owner(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.s.dir().join("status")).ok()?;
        let line = text.lines().find_map(|l| l.strip_prefix("owner="))?;
        Some(line.to_string())
    }
}

/// Stops (`SIGSTOP`) or continues (`SIGCONT`) a waiter its test spawned.
fn signal(w: &Reap, sig: i32) {
    // SAFETY: a signal to the caller's own child, not reaped yet.
    assert_eq!(unsafe { libc::kill(w.id() as i32, sig) }, 0);
}

/// ⟨TLS-499⟩ Two waiters, both marked short of memory while A holds the slot: the
/// older one gets it once memory is back, also when the younger looks first. W1 is
/// stopped, so only W2 looks after A's release: its mark is old, but it could run
/// now. Nor does an acquire with no floor (land's) go past it.
///
/// Mutations: `ahead` passes every ticket marked `mem`, as before -> W2 takes the
/// slot ahead of W1 (red); only a caller with floor 0 passes them -> W2 is named
/// the oldest (red).
#[test]
fn cdo_slot_an_old_memory_mark_does_not_lose_the_place() {
    let m = MemSlot::held(5);
    let mut w1 = m.short_waiter("w1", "13", 1);
    let mut w2 = m.short_waiter("w2", "13", 2);
    signal(&w1, libc::SIGSTOP);
    m.set_free(40);
    m.release("A");
    // Several of W2's polls (1 s each).
    std::thread::sleep(std::time::Duration::from_millis(3500));
    assert!(
        w2.try_wait().unwrap().is_none(),
        "W2 took the slot ahead of W1"
    );
    let (code, text) = m.try_take("0");
    assert_eq!(code, Some(1), "an acquire jumped W1: {text}");
    // W1 by its PID: W2's own ticket would refuse it too.
    let first = format!("came first (the oldest is PID {})", w1.id());
    assert!(text.contains(&first), "{text}");

    signal(&w1, libc::SIGCONT);
    assert_eq!(w1.wait().unwrap().code(), Some(0));
    assert_eq!(m.owner().as_deref(), Some("w1"));
    assert!(w2.try_wait().unwrap().is_none(), "W2 still waits");
    m.release("w1");
    assert_eq!(w2.wait().unwrap().code(), Some(0));
    assert_eq!(m.owner().as_deref(), Some("w2"));
    m.release("w2");
}

/// ⟨TLS-499⟩ A waiter that still cannot run is passed: 20 GB come free, W1 needs 30,
/// W2 needs 13. W1 keeps its ticket.
///
/// Mutation: `ahead` counts every ticket marked `mem` -> W2 waits on (red).
#[test]
fn cdo_slot_a_waiter_still_short_of_memory_is_passed() {
    let m = MemSlot::held(5);
    let _w1 = m.short_waiter("w1", "30", 1);
    let before = m.tickets();
    let mut w2 = m.short_waiter("w2", "13", 2);
    m.set_free(20);
    m.release("A");
    until("W2 took the slot past W1", &|| {
        m.owner().as_deref() == Some("w2")
    });
    assert_eq!(w2.wait().unwrap().code(), Some(0));
    assert_eq!(m.tickets(), before, "W1 lost its place");
    m.release("w2");
}

/// ⟨TLS-499⟩ A ticket of a cdo-slot from before the floor's line: marked `mem`, it is
/// passed as that copy passes it, however much memory is free.
///
/// Mutation: `ahead` reads a missing floor as one that fits -> refused (red).
#[test]
fn cdo_slot_an_older_copys_memory_ticket_is_passed() {
    let m = MemSlot::held(5);
    let w1 = m.short_waiter("w1", "13", 1);
    signal(&w1, libc::SIGSTOP);
    let ticket = &m.tickets()[0];
    let text = std::fs::read_to_string(ticket).unwrap();
    std::fs::write(ticket, format!("{}\n", text.lines().next().unwrap())).unwrap();
    m.set_free(40);
    m.release("A");
    let (code, text) = m.try_take("13");
    assert_eq!(code, Some(0), "{text}");
    m.release("D");
}

/// ⟨TLS-88⟩ Waiters are served in arrival order. While A holds the slot, W1 then
/// W2 wait. When A releases, A's own immediate acquire goes behind them and
/// times out. W1 takes the slot and W2 keeps waiting. W2 is then killed outright
/// (no trap removes its ticket), and its dead ticket must not block the next
/// acquire.
///
/// Mutations: the queue check dropped from `acquire` -> A re-takes the slot
/// ahead of W1 (red); `ahead` keeping dead tickets -> the acquire after W2's
/// SIGKILL waits forever (red).
#[test]
fn cdo_slot_serves_waiters_in_arrival_order() {
    let s = Slot::new();
    let waiter = |session: &str, owner: &str| waiter(&s, owner, "fifo", session, "1", "0");
    let tickets = || {
        std::fs::read_dir(s.dir().join("queue"))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    let owner = || {
        std::fs::read_to_string(s.dir().join("status"))
            .ok()
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("owner=").map(str::to_string))
            })
    };

    let (code, text) = s.run("A", &["acquire", "a", "first"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let mut w1 = waiter("B", "w1");
    until("W1 queued", &|| tickets() == 1);
    let mut w2 = waiter("C", "w2");
    until("W2 queued", &|| tickets() == 2);

    // A releases and at once asks again: it is behind W1 and W2 now.
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let (code, text) = s.run(
        "A",
        &["acquire", "a", "again", "--wait", "--timeout", "3"],
        &[],
    );
    assert_eq!(
        code,
        Some(1),
        "A re-took the slot ahead of the waiters: {text}"
    );
    assert_eq!(w1.wait().unwrap().code(), Some(0), "W1 took the slot");
    assert_eq!(owner().as_deref(), Some("w1"));
    assert_eq!(tickets(), 1, "W2 still waiting");

    // W2 dies outright while waiting; W1 releases; the dead ticket is skipped.
    w2.kill().unwrap();
    w2.wait().unwrap();
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
    let (code, text) = s.run(
        "D",
        &["acquire", "d", "after", "--wait", "--timeout", "10"],
        &[],
    );
    assert_eq!(
        code,
        Some(0),
        "a dead waiter's ticket blocked the slot: {text}"
    );
    assert_eq!(tickets(), 0, "every ticket gone");
    assert_eq!(s.run("D", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-150 case 3⟩ A probe never reads another probe as a timing. A slow
/// probe (here a stand-in that holds `probe.lock`, then the timing lock
/// exclusive, until the test lets it go: a probe's instant stretched by a
/// loaded host) makes a probe started meanwhile wait in the queue; the stand-in
/// is let go once that probe is seen waiting there (an event, not a timer: sol,
/// case 3 r1), and the probe then finds no timing. Before, probes did not
/// queue: the second one's 0.1 s look found the lock busy and said `timed=1`
/// (the guard: "timed (its timing is starting)"), which failed
/// `cdo_slot_guard_refuses_other_sessions_while_held` under a landing's load.
/// No CPU hog: the slowness is stated.
///
/// Mutation (2026-11-28): probe() no longer queueing on `probe.lock` -> the
/// probe never waits in the queue (red); restored, green.
#[test]
fn cdo_slot_a_probe_never_reads_another_probe_as_a_timing() {
    let s = Slot::new();
    // The slot folder exists before the stand-in's `flock` makes its files in it.
    std::fs::create_dir_all(s.dir()).unwrap();
    let queue = s.dir().join("probe.lock");
    let lock = s.dir().join("timed.lock");
    let release = s.0.path().join("release");
    // Bounded (TLS-178): a poller never outlives its test.
    let wait = wait_for(&release.display().to_string());
    let slow = stand_in(
        &s,
        "flock",
        &[
            "-x".as_ref(),
            queue.as_os_str(),
            "flock".as_ref(),
            "-x".as_ref(),
            lock.as_os_str(),
            "bash".as_ref(),
            "-c".as_ref(),
            wait.as_ref(),
        ],
    );
    until("the slow probe has both locks", &|| {
        std::process::Command::new("flock")
            .args(["-s", "-n"])
            .arg(&lock)
            .arg("true")
            .status()
            .unwrap()
            .code()
            == Some(1)
    });
    let mut probe = Reap(
        // A 120 s queue wait: only the event below decides (Fable, case 3 r2).
        s.cmd(
            "probe",
            &["probe"],
            &[("CDO_SLOT_TEST_PROBE_QWAIT_S", "120")],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    // The probe waits in the queue: a `flock -x -w` with the queue open.
    let queued = || {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
            .any(|e| {
                std::fs::read(e.path().join("cmdline"))
                    .is_ok_and(|c| c.starts_with(b"flock\0-x\0-w\0"))
                    && std::fs::read_dir(e.path().join("fd")).is_ok_and(|d| {
                        d.flatten()
                            .any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l == queue))
                    })
            })
    };
    until("the probe waits in the queue", &queued);
    std::fs::write(&release, "").unwrap();
    assert!(probe.0.wait().unwrap().success());
    let text = piped_text(&mut probe.0);
    assert_eq!(
        text.lines().next().unwrap_or_default(),
        "held=0 own=0 timed=0",
        "a probe read as a timing: {text}"
    );
    drop(slow);
}

/// ⟨TLS-150 case 3, sol r1, r2⟩ Three things about the probe queue: opening it
/// leaves the shell's stderr alone (an `exec {fd}<>f 2>/dev/null` silenced it
/// for good, and the command `run` starts with it); an acquire with --timeout
/// waits in it no longer than what is left of its deadline, in its own attempt
/// (the message that names the queue's holder says how long it waited) and in
/// its hold keeper's; and the holders named after an expired wait are read
/// within 2 s, so the guard still refuses a build beside a timing.
///
/// Mutations (2026-11-28): the open's redirect back on the `exec` -> the run's
/// command's stderr is lost (red); the cap at --timeout dropped -> "stayed
/// held 4 s" (red, r1); the keeper not taking the inherited deadlines -> the
/// keeper waits in the queue, no exit 0 (red); the holders read unbounded ->
/// the guard times out and allows (red); each restored, green.
#[test]
fn cdo_slot_the_probe_queue_keeps_stderr_and_the_timeout() {
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    // The timing lock exists, so the run's free-slot check probes it through
    // the queue (a probe of a missing lock returns before the queue).
    std::fs::write(s.dir().join("timed.lock"), "").unwrap();
    let (code, text) = s.run(
        "A",
        &[
            "run",
            "lane",
            "stderr",
            "--",
            "bash",
            "-c",
            "echo to-stderr >&2",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("to-stderr"),
        "the run's command lost its stderr: {text}"
    );

    // A queue held by a stopped probe (a stand-in), and a free slot.
    let queue = s.dir().join("probe.lock");
    assert!(
        queue.exists(),
        "precondition: the run went through the queue"
    );
    let held = stand_in(
        &s,
        "flock",
        &[
            "-x".as_ref(),
            queue.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("the stand-in has the queue", &|| {
        std::process::Command::new("flock")
            .args(["-x", "-n"])
            .arg(&queue)
            .arg("true")
            .status()
            .unwrap()
            .code()
            == Some(1)
    });
    // A 120 s queue wait (the test hook): an attempt that ignored the deadline
    // would wait it out. The acquire's own attempt says how long it waited; its
    // hold keeper's attempt (take_hold, in a fresh process with the inherited
    // deadlines) is silent, but waiting 120 s there would outlast spawn_keeper's
    // 60 s for the keeper: no exit 0 (sol, case 3 r2).
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "quick", "--timeout", "0"],
        &[("CDO_SLOT_TEST_PROBE_QWAIT_S", "120")],
    );
    assert_eq!(
        code,
        Some(0),
        "the keeper waited in the queue past --timeout 0: {text}"
    );
    assert!(
        text.contains("probe queue") && text.contains("stayed held 0.000000 s by PID"),
        "the queue wait past --timeout 0: {text}"
    );
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));

    // A timing runs while the queue stays held: the guard's probe waits its 4 s,
    // then names the queue's holders within 2 s (the test hook stalls that read
    // 60 s), and still refuses a build: an unbounded read would run the guard
    // past its 30 s, after which it allows (sol, case 3 r2).
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "timing", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let input = serde_json::json!({
        "tool_name": "Bash",
        "session_id": "B",
        "tool_input": { "command": "cargo build" },
    });
    let (code, text) = s.guard_raw_env(
        &input.to_string(),
        &[("CDO_SLOT_TEST_HOLDERS_STALL_S", "60")],
    );
    assert_eq!(
        code,
        Some(2),
        "the guard beside a timing, the queue's holders read stalled: {text}"
    );
    drop(tm);
    drop(held);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-89⟩ A process stuck on the timing lock (here a `flock -x` on it that
/// sleeps, as a stopped probe would be) blocks nobody for long: a timing gives
/// up after CDO_SLOT_LOCK_WAIT_S with exit 5, naming the PID that has it, and
/// takes nothing; `status` answers at once (and says a timing runs: the lock is
/// taken, the safe reading). (The hang behind this test: a SIGSTOPped waiter
/// held a lock and `release` waited 2h43m.)
///
/// Mutation (2026-11-19): `take_timed` waiting without `-w` -> the timing is
/// still waiting at the test's 10 s deadline (red); restored, green.
///
/// The keeper that reports the refusal writes its "fail <why>" and ends; the
/// acquire must still read it once it sees the keeper gone (TLS-89's
/// 3x-under-load check: the full suite's copy of this test lost the PID
/// that way). The CDO_SLOT_TEST_PAUSE_SPAWN_S hook makes it happen every time.
/// Mutation (2026-11-19): the ready re-check after the keeper is gone dropped
/// -> "the timing lock was not taken", no PID (red); restored, green.
#[test]
fn cdo_slot_a_stuck_lock_fails_loudly_and_readers_go_on() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    // -o: its `sleep` does not keep the lock once flock is killed.
    let lock = s.dir().join("timed.lock");
    let stuck = stand_in(
        &s,
        "flock",
        &[
            "-x".as_ref(),
            "-o".as_ref(),
            lock.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("the stand-in has the lock", &|| {
        s.probe().ends_with("timed=1")
    });
    // An outcome, not a time (TLS-150): a reader that took the lock would wait
    // past the slot's watchdog (the lock is held 600 s, its wait 900 s), which
    // then kills it: no exit 1.
    let (code, text) = s.run("B", &["status"], &[("CDO_SLOT_LOCK_WAIT_S", "900")]);
    assert_eq!(code, Some(1), "a reader waited for the lock: {text}");
    let t = sleeper();
    let tpid = t.id().to_string();
    let mut timing = s.cmd(
        "A",
        &["acquire", "lane", "stuck", "--bind", &tpid, "--timed"],
        // The SPAWN pause lets the timing keeper write its "fail <why>" and end
        // between the acquire's ready check and its liveness check.
        &[
            ("CDO_SLOT_LOCK_WAIT_S", "2"),
            ("CDO_SLOT_TEST_PAUSE_SPAWN_S", "3"),
        ],
    );
    let mut timing = Reap(
        timing
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    // The break (no -w) waits until the watchdog kills it (TLS-150: no clock).
    let code = timing.0.wait().unwrap().code();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut timing.0.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(code, Some(5), "{err}");
    assert!(
        err.contains("timing lock") && err.contains(&format!("PID {}", stuck.id())),
        "{err}"
    );
}

/// ⟨TLS-89⟩ The holder writes its status whole (write, then rename), and puts
/// the hold id last: a reader polling while the write is half way (the
/// CDO_SLOT_TEST_WRITE_PAUSE_S hook writes the first third, pauses, then the
/// rest) never prints a part of it, only "still writing" or the whole hold.
///
/// Mutation (2026-11-19): both guards broken (the status written in place, and
/// `hid` moved to the first line) -> "held by  () since" (red). Breaking only
/// one stays green, recorded as a property: a part without the id line names
/// no hold the reader can trust, and a renamed file is never partial.
///
/// ⟨TLS-127⟩ "Still writing" once ended 5 s after the lock was taken, and this
/// test's pause plus reads passed that on a loaded host ("held by an unknown
/// holder"). The writer now keeps the publish lock until its status is in, so
/// "still writing" lasts exactly as long as the write; see
/// `cdo_slot_a_slow_take_is_still_writing_not_unknown`.
#[test]
fn cdo_slot_a_reader_never_sees_a_half_written_status() {
    let s = Slot::new();
    // The status write paused until the reads are done (a handshake: a fixed
    // 3 s pause could end before a loaded test read once inside it).
    let mut writer = s.bg(
        "A",
        &["acquire", "lane", "halfway"],
        &[
            ("CDO_SLOT_TEST_WRITE_PAUSE_S", "60"),
            ("CDO_SLOT_TEST_WRITE_RESUME", "/status"),
        ],
    );
    s.wait_paused();
    let until_t = std::time::Instant::now() + std::time::Duration::from_millis(2000);
    let mut reads = 0;
    while std::time::Instant::now() < until_t {
        let (_, text) = s.run("B", &["status"], &[]);
        // The whole hold ends with its last described field (the session); a
        // part read as a hold would end in an empty one.
        assert!(
            text.starts_with("held (its holder is still writing its status)")
                || (text.starts_with("held by lane (halfway) since")
                    && text.trim_end().ends_with("session A")),
            "a reader saw a half-written status: {text}"
        );
        reads += 1;
    }
    assert!(reads > 0);
    s.resume();
    assert_eq!(writer.0.wait().unwrap().code(), Some(0));
    let (_, text) = s.run("B", &["status"], &[]);
    assert!(text.starts_with("held by lane (halfway) since"), "{text}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-127⟩ A holder between its hold lock and its status is "still writing"
/// however long that takes. It used to be judged by the lock file's age (under
/// 5 s), so a take slowed past 5 s (host load 150, a suspend, or the test
/// above, whose 3 s write pause and 2 s of reads start after the lock is taken)
/// read as "held by an unknown holder". Now the holder keeps the publish lock
/// (shared) from before its hold lock until its status is renamed in, and a
/// reader asks that lock. Here the lock file is aged by 60 s to stand for the
/// slow take. A lock held by a process that never writes a status is still an
/// unknown holder.
///
/// Mutation (2026-11-24): `describe` without the publish-lock check (the old
/// age rule back) -> "a slow take read as: held by an unknown holder (no status
/// names it) since" (red); restored, green.
#[test]
fn cdo_slot_a_slow_take_is_still_writing_not_unknown() {
    let s = Slot::new();
    let age_lock = || {
        let aged = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(s.dir().join("lock"))
            .unwrap()
            .set_modified(aged)
            .unwrap();
    };
    // A status of an older hold, naming a dead id, as on every real take.
    assert_eq!(s.run("A", &["acquire", "lane", "first"], &[]).0, Some(0));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let mut taker = s.bg(
        "A",
        &["acquire", "lane", "slow"],
        &[("CDO_SLOT_TEST_PAUSE_PUBLISH_S", "60")],
    );
    s.wait_paused();
    age_lock();
    let (_, text) = s.run("B", &["status"], &[]);
    assert!(
        text.starts_with("held (its holder is still writing its status)"),
        "a slow take read as: {text}"
    );
    s.resume();
    assert_eq!(taker.0.wait().unwrap().code(), Some(0));
    let (_, text) = s.run("B", &["status"], &[]);
    assert!(text.starts_with("held by lane (slow) since"), "{text}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));

    // A holder that never writes a status (not a cdo-slot take) stays unknown.
    // --no-fork: the process Reap kills is the one that has the lock.
    let lock = s.dir().join("lock");
    let _stranger = stand_in(
        &s,
        "flock",
        &[
            "--no-fork".as_ref(),
            "-x".as_ref(),
            lock.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("the stranger holds the lock", &|| {
        s.probe().starts_with("held=1")
    });
    age_lock();
    let (_, text) = s.run("B", &["status"], &[]);
    assert!(
        text.starts_with("held by an unknown holder (no status names it)"),
        "{text}"
    );
}

/// ⟨TLS-127⟩ A reader whose first status read came before a take renamed its
/// status in, and whose publish probe comes after the take let the publish lock
/// go, reads the status once more and names the new holder. The READ hook holds
/// the reader between the two steps while the take finishes in that window.
///
/// Mutation (2026-11-24): the second read in `state` dropped -> "the finished
/// take read as: held by an unknown holder (no status names it)" (red);
/// restored, green.
#[test]
fn cdo_slot_a_take_that_finishes_mid_read_is_named() {
    let s = Slot::new();
    // A status of an older hold, naming a dead id: the reader's first read.
    assert_eq!(s.run("A", &["acquire", "lane", "first"], &[]).0, Some(0));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    let mut taker = s.bg(
        "A",
        &["acquire", "lane", "late"],
        &[("CDO_SLOT_TEST_PAUSE_PUBLISH_S", "60")],
    );
    s.wait_paused();
    let reader = s
        .cmd("B", &["status"], &[("CDO_SLOT_TEST_PAUSE_READ_S", "60")])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    s.wait_paused();
    // The take finishes: status renamed in, publish lock let go.
    s.resume();
    assert_eq!(taker.0.wait().unwrap().code(), Some(0));
    std::fs::write(s.dir().join("resume-read"), "").unwrap();
    let out = reader.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.starts_with("held by lane (late) since"),
        "the finished take read as: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-127 review r1, Fable⟩ A hold released after a reader saw the hold lock
/// held, and before it read the status, leaves no live id and no publish lock.
/// The reader probes the hold lock once more and reads the slot as free: a
/// `status` says "free", and an `acquire` without --wait takes it, instead of
/// "held by an unknown holder" with an empty holder list. The HELD hook holds
/// each reader in that window while the test releases. A third case keeps the
/// publish lock taken (shared, as a take attempt would) during the release: the
/// reader must still read free, not "still writing" (review r2, Fable).
///
/// Mutation (2026-11-24): the hold-lock re-probe in `state` dropped -> "a
/// released hold read as: held by an unknown holder (no status names it)"
/// (red); restored, green.
/// Mutation (2026-11-24, review r2): the first publish probe's hold-lock
/// re-probe dropped (`writing=1` at once) -> "a released hold read as: held
/// (its holder is still writing its status)" (red); restored, green.
#[test]
fn cdo_slot_a_release_during_a_read_reads_free() {
    let s = Slot::new();
    let held = [("CDO_SLOT_TEST_PAUSE_HELD_S", "60")];
    for (args, publish_taken) in [
        (&["status"][..], false),
        (&["acquire", "lane", "next"][..], false),
        (&["status"][..], true),
    ] {
        assert_eq!(s.run("A", &["acquire", "lane", "first"], &[]).0, Some(0));
        let publish = s.dir().join("publish.lock");
        let _publish = publish_taken.then(|| {
            stand_in(
                &s,
                "flock",
                &[
                    "--no-fork".as_ref(),
                    "-s".as_ref(),
                    publish.as_os_str(),
                    "sleep".as_ref(),
                    "600".as_ref(),
                ],
            )
        });
        if publish_taken {
            until("the publish lock is taken", &|| {
                std::process::Command::new("flock")
                    .args(["-x", "-n"])
                    .arg(s.dir().join("publish.lock"))
                    .arg("true")
                    .status()
                    .unwrap()
                    .code()
                    == Some(1)
            });
        }
        let reader = s
            .cmd("B", args, &held)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        s.wait_paused();
        assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
        s.resume();
        let out = reader.wait_with_output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "a released hold read as: {text}"
        );
        if args[0] == "status" {
            assert_eq!(text.trim_end(), "free", "a released hold read as: {text}");
        } else {
            let (_, now) = s.run("B", &["status"], &[]);
            assert!(now.starts_with("held by lane (next) since"), "{now}");
            assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
        }
    }
}

/// ⟨TLS-127 review, sol⟩ A publish lock that cannot be probed does not undo a
/// confirmed hold: a stranger holds the hold lock, `publish.lock` is a regular
/// file nobody may read (mode 000: flock cannot open it), and the guard still
/// refuses another session's CDO command. The publish probe is best effort: a
/// failed one used to end `probe` (exit 5) before its decision line, and the
/// guard then let the command run.
///
/// Mutation (2026-11-25): `publish_busy` calling `probe` outside its subshell
/// (its exit 5 ends the script) -> "the guard let it run beside a held slot:
/// cdo-slot-guard: ... probe failed" (red, exit 0); restored, green. (Then with
/// a socket as `publish.lock`; since review r2 a socket is refused before any
/// open, so the test uses an unreadable regular file to keep pinning this.)
#[test]
fn cdo_slot_an_unprobeable_publish_lock_keeps_the_hold() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    let publish = s.dir().join("publish.lock");
    std::fs::write(&publish, "").unwrap();
    std::fs::set_permissions(&publish, std::fs::Permissions::from_mode(0o000)).unwrap();
    // As root the mode would not stop the open: the test would prove nothing.
    assert!(
        std::fs::File::open(&publish).is_err(),
        "precondition: publish.lock cannot be opened"
    );
    let lock = s.dir().join("lock");
    let _stranger = stand_in(
        &s,
        "flock",
        &[
            "--no-fork".as_ref(),
            "-x".as_ref(),
            lock.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    // Asked of the lock itself, not of `probe` (the code under test).
    until("the stranger holds the lock", &|| {
        lock.exists()
            && std::process::Command::new("flock")
                .args(["-s", "-n"])
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .code()
                == Some(1)
    });
    let (code, text) = s.guard("B", "scripts/cdo-gate --only harness");
    assert_eq!(
        code,
        Some(2),
        "the guard let it run beside a held slot: {text}"
    );
}

/// ⟨TLS-127 review r2, sol⟩ A `publish.lock` that is not a regular file is
/// never opened: opening a FIFO with no writer blocks, so the guard's probe hung
/// until the guard cut it (30 s) and then let the command run. With a stranger
/// holding the hold lock and a FIFO as `publish.lock`, the guard refuses at
/// once, and a take refuses ("not a regular file") instead of blocking.
///
/// Mutation (2026-11-26): the regular-file check in `publish_busy` dropped ->
/// "the guard let it run beside a held slot" after the guard's 30 s cut (red);
/// restored, green. Since review r3 the reader also opens the file read-write,
/// which never blocks, so the check is one of two guards: the mutation now drops
/// the check AND makes the open read-only (`exec 9<`); each alone stays green.
#[test]
fn cdo_slot_a_fifo_publish_lock_is_never_opened() {
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    let publish = s.dir().join("publish.lock");
    let status = std::process::Command::new("mkfifo")
        .arg(&publish)
        .status()
        .unwrap();
    assert!(status.success(), "mkfifo");
    let lock = s.dir().join("lock");
    let stranger = stand_in(
        &s,
        "flock",
        &[
            "--no-fork".as_ref(),
            "-x".as_ref(),
            lock.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("the stranger holds the lock", &|| {
        lock.exists()
            && std::process::Command::new("flock")
                .args(["-s", "-n"])
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .code()
                == Some(1)
    });
    // Outcomes, not times (TLS-150): a guard whose probe hangs on the FIFO is
    // cut at its 30 s timeout and allows (exit 0); a take that opens it waits
    // until the slot's watchdog kills it (no exit 1).
    let (code, text) = s.guard("B", "scripts/cdo-gate --only harness");
    assert_eq!(
        code,
        Some(2),
        "the guard let it run beside a held slot: {text}"
    );
    drop(stranger);
    until("the stranger let go", &|| s.probe().starts_with("held=0"));
    let (code, text) = s.run("A", &["run", "lane", "fifo", "--", "true"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is not a regular file"), "{text}");
}

/// ⟨TLS-127 review, sol⟩ A take waits for the publish lock only so long, and
/// never holds the hold lock meanwhile: with a stuck exclusive holder of
/// `publish.lock` (a stopped reader's probe), a `run` and a keeper-backed
/// `acquire --wait` each fail after CDO_SLOT_LOCK_WAIT_S (2 s) with a message
/// that names the publish lock, and the hold lock reads free throughout. Under a
/// 60 s lock wait, an `acquire --timeout 2` waits for the publish lock what is
/// left of its 2 s at the attempt (the message's "held for X s", X <= 2), and
/// an `acquire --timeout 0` does not wait at all ("held for 0.000000 s").
///
/// Mutations (2026-11-25): the hold lock taken before the publish lock in
/// `take_hold` -> "the hold lock was taken while waiting for the publish lock"
/// (red); the publish wait not cut to --timeout -> "the publish wait outlasted
/// --timeout" (red, after 60 s); each restored, green.
/// Mutation (2026-11-26, review r2): the wait rounded up to whole seconds with
/// at least 1 s (the r1 rule) -> "--timeout 0 still waited: ... held for 1 s"
/// (red); restored, green.
#[test]
fn cdo_slot_a_stuck_publish_lock_refuses_takes_in_bounds() {
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    let publish = s.dir().join("publish.lock");
    std::fs::write(&publish, "").unwrap();
    let _stuck = stand_in(
        &s,
        "flock",
        &[
            "--no-fork".as_ref(),
            "-x".as_ref(),
            publish.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("the stand-in has the publish lock", &|| {
        std::process::Command::new("flock")
            .args(["-s", "-n"])
            .arg(&publish)
            .arg("true")
            .status()
            .unwrap()
            .code()
            == Some(1)
    });
    // Each take, polled until it ends: (exit, output, seconds, hold lock ever held).
    let take = |args: &[&str], env: &[(&str, &str)]| {
        let started = std::time::Instant::now();
        let mut child = s
            .cmd("A", args, env)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut held = false;
        while child.try_wait().unwrap().is_none() {
            held |= s.probe().starts_with("held=1");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let out = child.wait_with_output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text, started.elapsed(), held)
    };
    let two = [("CDO_SLOT_LOCK_WAIT_S", "2")];
    for args in [
        &["run", "lane", "ran", "--", "true"][..],
        &["acquire", "lane", "kept", "--wait"][..],
    ] {
        let (code, text, _, held) = take(args, &two);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains("the publish lock") && text.contains("held for 2 s"),
            "{args:?}: {text}"
        );
        assert!(
            !held,
            "{args:?}: the hold lock was taken while waiting for the publish lock"
        );
        assert_eq!(s.probe(), "held=0 own=0 timed=0", "{args:?}");
    }
    // The seconds the take waited, from its message "held for X s".
    let waited = |text: &str| -> f64 {
        let x = text
            .split("held for ")
            .nth(1)
            .and_then(|r| r.split(' ').next())
            .unwrap_or_else(|| panic!("no wait in: {text}"));
        x.parse()
            .unwrap_or_else(|_| panic!("wait {x:?} in: {text}"))
    };
    // The bound is half the lock wait (TLS-150: derived, not a guess at host
    // speed): a take that ignored --timeout 2 waits the whole 120 s.
    let lock_wait = 120;
    let long = [("CDO_SLOT_LOCK_WAIT_S", "120")];
    let (code, text, took, _) = take(
        &["acquire", "lane", "timed-out", "--wait", "--timeout", "2"],
        &long,
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        waited(&text) <= 2.0 && took < std::time::Duration::from_secs(lock_wait / 2),
        "the publish wait outlasted --timeout ({took:?}): {text}"
    );
    let (code, text, _, _) = take(
        &["acquire", "lane", "no-time", "--wait", "--timeout", "0"],
        &long,
    );
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(waited(&text), 0.0, "--timeout 0 still waited: {text}");
}

/// ⟨TLS-127 review r3, sol⟩ A host suspend between an acquire's handoff and its
/// keeper's publish-lock attempt does not use up the --timeout: the deadline
/// the keeper gets is on CLOCK_MONOTONIC, which stops in a suspend (the wall
/// clock is only the fall back). The keeper is held in the TAKE hook for 6 s,
/// all of them "suspended" (`CDO_HOST_SUSPENDED_FILE` 100 -> 106), so of a
/// 10 s --timeout it still waits most for the stuck publish lock (over 5 s, at
/// most 10 s); on the wall clock it would have had at most 4 s left.
///
/// Mutation (2026-11-26): the take using the wall-clock deadline only ->
/// "the suspend used up the publish wait: ... held for 3.9... s" (red);
/// restored, green.
#[test]
fn cdo_slot_a_suspend_during_the_handoff_keeps_the_publish_wait() {
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    let publish = s.dir().join("publish.lock");
    std::fs::write(&publish, "").unwrap();
    let _stuck = stand_in(
        &s,
        "flock",
        &[
            "--no-fork".as_ref(),
            "-x".as_ref(),
            publish.as_os_str(),
            "sleep".as_ref(),
            "600".as_ref(),
        ],
    );
    until("the stand-in has the publish lock", &|| {
        std::process::Command::new("flock")
            .args(["-s", "-n"])
            .arg(&publish)
            .arg("true")
            .status()
            .unwrap()
            .code()
            == Some(1)
    });
    let reading = s.0.path().join("suspended");
    std::fs::write(&reading, "100").unwrap();
    let reading_s = reading.to_str().unwrap();
    let taker = s
        .cmd(
            "A",
            &["acquire", "lane", "handoff", "--wait", "--timeout", "10"],
            &[
                ("CDO_SLOT_LOCK_WAIT_S", "60"),
                ("CDO_SLOT_TEST_PAUSE_TAKE_S", "60"),
                ("CDO_HOST_SUSPENDED_FILE", reading_s),
            ],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    s.wait_paused();
    // Six seconds pass in the keeper's window, all of them suspended.
    let paused_at = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_secs(6));
    let slept = paused_at.elapsed().as_secs();
    std::fs::write(&reading, format!("{}", 100 + slept)).unwrap();
    s.resume();
    let out = taker.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    let x: f64 = text
        .split("held for ")
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .and_then(|x| x.parse().ok())
        .unwrap_or_else(|| panic!("no wait in: {text}"));
    assert!(
        x > 5.0 && x <= 10.0,
        "the suspend used up the publish wait: {text}"
    );
}

/// ⟨TLS-89⟩ Concurrent takers: six sessions at once run timed and untimed
/// `run`s, bound timed acquires whose process then ends, and `status`, while a
/// checker reads `status` throughout:
/// - every `status` exits 0 or 1 and shows no half-read line (an empty owner,
///   reason or time);
/// - every command ends with an expected code (0 ran, 1 held, 4 shared, 6 a
///   timed refusal), never a crash;
/// - some timing really ran (a run of only refusals proves nothing; review r6,
///   sol);
/// - at the end the slot is free and no timing runs.
#[test]
fn cdo_slot_state_holds_under_concurrent_takers() {
    let s = Slot::new();
    let run = |session: &str, args: &[&str]| -> (Option<i32>, String) {
        s.run(session, args, &[("CDO_SLOT_TIMED_WAIT_S", "5")])
    };
    let bad_line = |l: &str| {
        l.contains("held by  (")
            || l.contains("() since")
            || l.contains("timed by  since")
            || l.contains("since  (")
            || l.ends_with("()")
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let seen_bad = std::sync::Mutex::new(Vec::<String>::new());
    let unexpected = std::sync::Mutex::new(Vec::<String>::new());
    let timed_ran = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|sc| {
        sc.spawn(|| {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let (code, text) = run("checker", &["status"]);
                if !matches!(code, Some(0 | 1)) {
                    seen_bad.lock().unwrap().push(format!("{code:?}: {text}"));
                }
                for l in text.lines().filter(|l| bad_line(l)) {
                    seen_bad.lock().unwrap().push(l.to_string());
                }
            }
        });
        let workers: Vec<_> = (0..6)
            .map(|w| {
                let (run, unexpected, timed_ran) = (&run, &unexpected, &timed_ran);
                sc.spawn(move || {
                    let session = format!("S{w}");
                    for i in 0..4 {
                        let kind = (w + i) % 4;
                        let (code, text) = match kind {
                            0 => run(&session, &["run", "lane", "t", "--timed", "--", "true"]),
                            1 => run(&session, &["run", "lane", "u", "--", "true"]),
                            2 => {
                                let mut t = Reap(
                                    owned(std::process::Command::new("sleep").arg("1"))
                                        .spawn()
                                        .unwrap(),
                                );
                                let tpid = t.id().to_string();
                                let r = run(
                                    &session,
                                    &["acquire", "lane", "b", "--bind", &tpid, "--timed", "--wait"],
                                );
                                let _ = t.0.wait();
                                r
                            }
                            _ => run(&session, &["status"]),
                        };
                        if (kind == 0 || kind == 2) && matches!(code, Some(0 | 4)) {
                            timed_ran.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if !matches!(code, Some(0 | 1 | 4 | 6)) {
                            unexpected.lock().unwrap().push(format!("{code:?}: {text}"));
                        }
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let bad = seen_bad.into_inner().unwrap();
    assert!(bad.is_empty(), "bad status reads: {bad:?}");
    let unexpected = unexpected.into_inner().unwrap();
    assert!(unexpected.is_empty(), "unexpected outcomes: {unexpected:?}");
    assert!(timed_ran.into_inner() > 0, "no timing ever ran");
    until("the slot came free", &|| {
        run("checker", &["status"]) == (Some(0), "free\n".into())
    });
}

/// ⟨TLS-89, found by TLS-92's gate⟩ A reader takes every field from ONE read of
/// the status. Read field by field from the file, a status replaced between
/// `session` and `bound` made another run's BOUND hold read as this session's
/// own unbound one ("already yours" with empty fields; cdo-speed's timed hold
/// then failed). Here session A holds the slot bound to a sleeper; a second
/// acquire by A pauses between reading `session` and `bound` (the
/// CDO_SLOT_TEST_PAUSE_S hook) while the test removes the status file. It must
/// still see a hold that is not its own: refused (exit 1), not exit 4.
///
/// Mutation (2026-11-18): `field` reading the status FILE again instead of the
/// loaded copy -> "already yours", exit 4 (red); restored, green.
#[test]
fn cdo_slot_reads_the_status_once_per_check() {
    let s = Slot::new();
    let held = sleeper();
    let pid = held.id().to_string();
    let (code, text) = s.run("A", &["acquire", "land", "bound hold", "--bind", &pid], &[]);
    assert_eq!(code, Some(0), "{text}");
    let second = s
        .cmd(
            "A",
            &["acquire", "lane", "second"],
            &[("CDO_SLOT_TEST_PAUSE_S", "60")],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Remove it only once the reader is inside the window (review r3, sol).
    s.wait_paused();
    std::fs::remove_file(s.dir().join("status")).unwrap();
    s.resume();
    let out = second.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    drop(held);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(!text.contains("already yours"), "{text}");
}

/// ⟨TLS-89 review r6, sol: the P2s of the file-and-liveness design⟩ Each
/// decision is a lock probe, so:
/// - #1: a timing T1 and a second timing T2 that joined it: T1 killed outright,
///   every probe after it still says timed (T2's lock), never a gap.
/// - #3: a run that took the slot ends while a token-sharing timing it started
///   runs on: still held (the sharer inherited the hold) and timed, until the
///   sharer ends; then free.
/// - #4: an `acquire --timed` killed outright while it waits for a build: its
///   hold and its timing go with it (both keepers watch it until it says go),
///   though the bound process lives.
///
/// Mutations (2026-11-19): `timed_now` deciding from the first timing file's
/// PID (`alive $(field pid)`) -> #1 reads untimed after T1's kill (red; the
/// files sort by random id, so this break shows only when T1's file sorts
/// first: the proof run did; since TLS-135 r8 #1 runs its two timings one
/// after the other, so this break no longer applies); the keeper's writer watch dropped (wait for go
/// only) -> #4 stays held (red); `state`'s mine test written `a || b && c`
/// (bash groups it `(a || b) && c`, so a token share of a run's bound hold is
/// not "mine") -> #3's sharer waits and nothing is timed (red). Each restored,
/// green.
#[test]
fn cdo_slot_decides_from_locks_alone() {
    let s = Slot::new();
    // #1.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t1 = sleeper();
    let t2 = sleeper();
    let (p1, p2) = (t1.id().to_string(), t2.id().to_string());
    // One timing at a time (TLS-135 r8): the second starts once the first,
    // killed with its bound process, has ended; probes read timed throughout.
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "first", "--bind", &p1, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    drop(t1);
    until("the first timing ended", &|| {
        s.probe() == "held=1 own=0 timed=0"
    });
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "second", "--bind", &p2, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    for _ in 0..15 {
        assert!(
            s.probe().ends_with("timed=1"),
            "a probe read untimed while the second timing ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let (_, text) = s.run("B", &["status"], &[]);
    assert!(text.contains("(second)"), "{text}");
    drop(t2);
    until("both timings ended", &|| {
        s.probe() == "held=1 own=0 timed=0"
    });
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));

    // #3: the run took the slot, started a sharer (its token), and ends first.
    // Its output away: the sharer must not keep the run's output pipe open.
    // The taker ends only once the sharer's timing runs (review r7, sol: a fixed
    // sleep could end it first). The sharer runs 20 s: far longer than the
    // taker's end and the check below take on a loaded host (it was 4 s).
    let inner = format!(
        "bash {SLOT} run lane sharer --timed -- sleep 20 >/dev/null 2>&1 & \
         timeout 300 bash -c 'until bash {SLOT} probe | grep -q timed=1; do sleep 0.1; done'"
    );
    let (code, text) = s.run(
        "A",
        &["run", "lane", "taker", "--", "bash", "-c", &inner],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        s.probe(),
        "held=1 own=0 timed=1",
        "the hold or the timing ended with the run while its sharer timed"
    );
    until("free once the sharer ended", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });

    // #4.
    let fake_name = format!("t89d{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let b = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let bound = sleeper();
    let bpid = bound.id().to_string();
    let mut waiting = s.bg(
        "A",
        &["acquire", "lane", "killed", "--bind", &bpid, "--timed"],
        &[
            ("CDO_SLOT_BUILD_NAMES", fake_name.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "60"),
        ],
    );
    until("held and timed while it waits", &|| {
        s.probe() == "held=1 own=0 timed=1"
    });
    waiting.0.kill().unwrap();
    waiting.0.wait().unwrap();
    until("nothing left behind by the killed acquire", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });
    drop(b);
    drop(bound);
}

/// ⟨TLS-322⟩ Off x86-64 `acquire --timed` and `run --timed` are refused (exit 6) before
/// any ticket, lock or hold; the command never runs. An untimed run goes as before.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls322/proofs.md.
#[test]
fn cdo_slot_timed_is_refused_off_x86_64() {
    let s = Slot::new();
    let ran = s.0.path().join("ran");
    let run = ["run", "lane", "t", "--", "touch", ran.to_str().unwrap()];
    let on_arm = |args: &[&str]| {
        let mut cmd = s.cmd("A", args, &[]);
        let out = crate::on_host(&mut cmd, "aarch64").output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let bound = sleeper();
    let bpid = bound.id().to_string();
    let mut timed_run = run.to_vec();
    timed_run.insert(3, "--timed");
    for args in [
        &timed_run[..],
        &["acquire", "lane", "t", "--bind", &bpid, "--timed"],
        &["acquire", "lane", "t", "--wait", "--bind", &bpid, "--timed"],
    ] {
        let (code, text) = on_arm(args);
        assert_eq!(code, Some(6), "{args:?}: {text}");
        assert!(
            text.contains("--timed refused: no timed run on this host (aarch64) but cdo-speed's"),
            "{args:?}: {text}"
        );
        let queued = std::fs::read_dir(s.dir().join("queue")).map_or(0, Iterator::count);
        assert_eq!(queued, 0, "{args:?}: a ticket is left");
        assert_eq!(s.probe(), "held=0 own=0 timed=0", "{args:?}");
        assert!(!ran.exists(), "{args:?}: the command ran");
    }
    let (code, text) = on_arm(&run);
    assert_eq!(code, Some(0), "{text}");
    assert!(ran.exists(), "{text}");
}

/// ⟨TLS-89⟩ A timing never starts beside a build: `run --timed` takes the timing
/// lock, waits for the build processes already running, and starts once they
/// end; still running at `CDO_SLOT_TIMED_WAIT_S` it refuses (exit 6, naming
/// their PIDs), runs nothing and frees the slot. Its own ancestors (the cargo
/// test that runs a timed script) are not waited for. An untimed run does not
/// wait.
///
/// The stand-in build is bash run through a symlink named `t89s<test pid>`
/// (matched by `pgrep -x`; unique, as `pgrep -x` sees the whole machine),
/// running two commands so it does not exec into `sleep`.
///
/// Mutations (2026-11-18): the timeout's refusal made `break` -> the run starts
/// beside the build (red); the ancestor exclusion dropped from `foreign_builds`
/// -> the run under the stand-in build refuses itself (red). Each restored,
/// green. (2026-12-01, TLS-164, on the declared clock) the drain's nap not
/// capped -> "the nap was not capped to the time left" (red); restored, green.
#[test]
fn cdo_slot_timed_waits_for_builds_and_refuses_beside_one() {
    let s = Slot::new();
    let fake_name = format!("t89s{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    // A symlink, not a copy: a copy still open for writing when another test
    // thread forks fails to exec ("Text file busy").
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let names = ("CDO_SLOT_BUILD_NAMES", fake_name.as_str());
    let ran = s.0.path().join("ran");
    let touch = ran.to_str().unwrap();

    // A build runs: refused after the wait, nothing run, the slot free.
    let mut b = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let bpid = b.id();
    let (code, text) = s.run(
        "A",
        &["run", "lane", "timing", "--timed", "--", "touch", touch],
        &[names, ("CDO_SLOT_TIMED_WAIT_S", "2")],
    );
    assert_eq!(code, Some(6), "{text}");
    assert!(
        text.contains("--timed refused") && text.contains(&format!("PID {bpid} ({fake_name})")),
        "{text}"
    );
    assert!(!ran.exists(), "the timed command ran beside a build");
    assert_eq!(
        s.run("A", &["status"], &[]).0,
        Some(0),
        "the refused run freed the slot"
    );

    // An untimed run does not wait for it.
    let (code, text) = s.run(
        "A",
        &["run", "lane", "plain", "--", "touch", touch],
        &[names],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(ran.exists());
    std::fs::remove_file(&ran).unwrap();

    // The build ends during the wait: the timed run starts then. The build is
    // ended only once the run says it waits for it (a fixed delay raced the
    // run's first scan on a loaded machine).
    let mut timed = s.cmd(
        "A",
        &["run", "lane", "timing", "--timed", "--", "touch", touch],
        // HANG, not 60 s: the run must still wait when the test, reading its
        // line, ends the build under a gate's load (TLS-150).
        &[names, ("CDO_SLOT_TIMED_WAIT_S", "300")],
    );
    let mut timed = Reap(
        timed
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let want = format!("waiting for build processes to end: PID {bpid}");
    let mut text = String::new();
    {
        use std::io::BufRead;
        let lines = std::io::BufReader::new(timed.0.stdout.take().unwrap()).lines();
        let mut ended = false;
        for line in lines {
            let line = line.unwrap();
            if line.contains(&want) && !ended {
                b.kill().unwrap();
                b.wait().unwrap();
                ended = true;
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    let code = timed.0.wait().unwrap().code();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(&want), "{text}");
    assert!(ran.exists());

    // Run under a build process (its ancestor): not waited for; inside, the
    // status names the timing.
    let inner = format!("bash {SLOT} run lane inner --timed -- bash -c 'bash {SLOT} status; true'");
    let mut under = scrubbed(std::process::Command::new(&fake));
    under
        .args(["-c", &format!("{inner}; true")])
        .env("CDO_SLOT_DIR", s.dir())
        .env("CLAUDE_CODE_SESSION_ID", "A");
    for (k, v) in BASE_ENV {
        under.env(k, v);
    }
    let out = crate::on_host(&mut under, "x86_64")
        .env("CDO_SLOT_BUILD_NAMES", &fake_name)
        .env("CDO_SLOT_TIMED_WAIT_S", "2")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("timed by lane since") && text.contains("(inner)"),
        "{text}"
    );
    assert!(!text.contains("refused"), "{text}");

    // Review r3 (sol): the wait never sleeps past its deadline. A build still
    // running at the 10 s deadline refuses then, even with a 120 s poll.
    // ⟨TLS-164⟩ On a declared awake clock (`CDO_AWAKE_TEST_CLOCK_FILE`, moved
    // only here), so no first scan on a loaded host spends the deadline before
    // a nap: with 10 s left the nap says 10 s; the break (sleeping a whole
    // poll) says 120 s. Then the clock reaches 10 s and the run refuses. The
    // build runs until the test ends it: one that ended by itself at 3 s could
    // end before a loaded host's first scan (TLS-102's stress run).
    // ⟨TLS-186⟩ The nap read is the one `awake_nap` was given (the clock's
    // naps log), not a second copy of it in the output. Mutation (2026-12-03):
    // the drain's `awake_nap "$nap_us"` made `awake_nap $((poll * 1000000))`
    // -> 120000000 (red); restored, green.
    let b7 = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let clock = s.0.path().join("awake-us");
    set_awake_clock(&clock, 0);
    let log = s.0.path().join("deadline.log");
    let text = || std::fs::read_to_string(&log).unwrap_or_default();
    let mut run = Reap(
        s.cmd(
            "A",
            &["run", "lane", "deadline", "--timed", "--", "true"],
            &[
                names,
                ("CDO_SLOT_TIMED_WAIT_S", "10"),
                ("CDO_SLOT_POLL_S", "120"),
                ("CDO_AWAKE_TEST_CLOCK_FILE", clock.to_str().unwrap()),
            ],
        )
        .stdout(log_file(&log))
        .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .spawn()
        .unwrap(),
    );
    until("the drain naps", &|| {
        nap_of(&clock, "cdo-slot:wait_builds", 0).is_some()
    });
    assert_eq!(
        nap_of(&clock, "cdo-slot:wait_builds", 0),
        Some(10_000_000),
        "the nap was not capped to the time left: {}",
        text()
    );
    set_awake_clock(&clock, 10);
    let rid = run.id();
    until("the run ends at its deadline", &|| !running(rid));
    let code = run.wait().unwrap().code();
    drop(b7);
    let text = text();
    assert_eq!(code, Some(6), "started beside a build: {text}");
    assert!(
        text.contains("build processes still running after 10 s"),
        "{text}"
    );

    // Review r1 (sol): a reason with a CR (which text-mode readers break into a
    // second line, where `timed by` lives) is refused.
    let (code, text) = s.run("A", &["acquire", "lane", "probe\rtimed by x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("one-line reason"), "{text}");
}

/// ⟨TLS-104⟩ A host suspend does not use up `run --timed`'s wait for builds: the
/// wait is wall-clock time, which keeps counting while a laptop sleeps (review,
/// Fable). A build runs and the wait is 10 s; once the run says it waits, the
/// host "sleeps" 60 s (`CDO_HOST_SUSPENDED_FILE` moves from 100 to 160). The
/// run says so and waits on awake time; the build is ended only 12 s after the
/// run started, past the 10 s wall-clock deadline (ending it at once passed even
/// with the wait on wall time: a first proof of this test came back green), and
/// the timed command runs (exit 0).
///
/// The budgets (ENG-168's task gate, 4 failures in 4 runs with 2 s and 5 s): on
/// a loaded machine the wait's first scan of the process table can itself take
/// over 2 s, so a 2 s wait refused before it printed the line the suspend is
/// injected on. 10 s leaves the scan room; the 60 s suspend puts the awake
/// deadline about 70 s out, far past the kill at 12 s.
///
/// Mutation (2026-11-20): the wait on wall time again (`slot_clocks` taking
/// `EPOCHREALTIME` for the awake clock) -> refused at 10 s, exit 6 (red);
/// restored, green. (TLS-105 moved `slot_clocks` into scripts/awake-clock's
/// `awake_read`, shared by every awake deadline.)
#[test]
fn cdo_slot_timed_wait_survives_a_host_suspend() {
    let s = Slot::new();
    let fake_name = format!("t104s{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let ran = s.0.path().join("ran");
    let touch = ran.to_str().unwrap();
    let reading = s.0.path().join("suspended");
    std::fs::write(&reading, "100").unwrap();
    let reading_s = reading.to_str().unwrap();
    let mut b = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let bpid = b.0.id();
    let mut timed = Reap(
        s.cmd(
            "A",
            &["run", "lane", "timing", "--timed", "--", "touch", touch],
            &[
                ("CDO_SLOT_BUILD_NAMES", fake_name.as_str()),
                ("CDO_SLOT_TIMED_WAIT_S", "10"),
                ("CDO_HOST_SUSPENDED_FILE", reading_s),
            ],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    let started = std::time::Instant::now();
    let mut text = String::new();
    {
        use std::io::BufRead;
        let lines = std::io::BufReader::new(timed.0.stdout.take().unwrap()).lines();
        for line in lines {
            let line = line.unwrap();
            if line.contains(&format!("waiting for build processes to end: PID {bpid}")) {
                std::fs::write(&reading, "160").unwrap();
            }
            if line.contains("the host slept 60 s during this wait") {
                // Past the 10 s wall-clock deadline, inside the awake one.
                let at = std::time::Duration::from_secs(12);
                std::thread::sleep(at.saturating_sub(started.elapsed()));
                b.0.kill().unwrap();
                b.0.wait().unwrap();
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    let mut err = String::new();
    std::io::Read::read_to_string(&mut timed.0.stderr.take().unwrap(), &mut err).unwrap();
    let code = timed.0.wait().unwrap().code();
    assert_eq!(code, Some(0), "{text}{err}");
    assert!(
        text.contains("the host slept 60 s during this wait"),
        "{text}"
    );
    assert!(ran.exists(), "{text}{err}");
}

/// ⟨TLS-105⟩ `acquire --wait --timeout` counts awake time: a host suspend does
/// not use up the timeout (review of TLS-104, Fable). B waits 2 s for A's hold;
/// once B says it waits (its clock is started by then), the host "sleeps" 10 s
/// (`CDO_HOST_SUSPENDED_FILE` 100 -> 110). B says so, still gives up (a real
/// awake timeout expires), but only about 12 s after it started: not at the 2 s
/// wall-clock deadline.
///
/// Mutation (2026-11-23): the timeout check on wall time again (`awake_us`
/// plus `awake_slept` seconds) -> gave up 2.2 s after the suspend (red);
/// restored, green. Review r1: `awake_slept` not updated after a report (in
/// scripts/awake-clock) -> the suspend line said twice (red); restored, green.
#[test]
fn cdo_slot_acquire_timeout_survives_a_host_suspend() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
    let reading = s.0.path().join("suspended");
    std::fs::write(&reading, "100").unwrap();
    let reading_s = reading.to_str().unwrap();
    let mut b = Reap(
        s.cmd(
            "B",
            &["acquire", "b", "late", "--wait", "--timeout", "2"],
            &[("CDO_HOST_SUSPENDED_FILE", reading_s)],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    let mut text = String::new();
    let mut slept_at = None;
    {
        use std::io::BufRead;
        let lines = std::io::BufReader::new(b.0.stdout.take().unwrap()).lines();
        for line in lines {
            let line = line.unwrap();
            if line.contains("waiting: held by a (hold)") && slept_at.is_none() {
                std::fs::write(&reading, "110").unwrap();
                slept_at = Some(std::time::Instant::now());
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    let mut err = String::new();
    std::io::Read::read_to_string(&mut b.0.stderr.take().unwrap(), &mut err).unwrap();
    let code = b.0.wait().unwrap().code();
    let after = slept_at.expect("B never said it waits").elapsed();
    assert_eq!(code, Some(1), "{text}{err}");
    assert!(err.contains("not taken after 2 s"), "{text}{err}");
    // Said exactly once (review r1, sol): each later read sees the same sleep.
    let said =
        "cdo-slot: --timeout: the host slept 10 s during this wait: it goes on that much longer";
    assert_eq!(text.matches(said).count(), 1, "{text}{err}");
    // The awake deadline is ~12 s out; the wall one passed 2 s after the start.
    assert!(
        after >= std::time::Duration::from_secs(8),
        "gave up {after:?} after the suspend: the suspend used up the timeout"
    );
}

/// ⟨TLS-105⟩ `go` (a keeper's go, CDO_SLOT_LOCK_WAIT_S) counts awake time. A
/// hold keeper is stopped before its go (as in the review r8 case below); once
/// the go file exists (its clock is started by then), the host "sleeps" 10 s.
/// The acquire says so once its 2 s wall deadline has passed, is still waiting
/// 5 s after the suspend, and when the keeper goes on then (SIGCONT) it takes
/// its go: the hold is taken (exit 0). That a real awake timeout still expires
/// is the review r8 case in `cdo_slot_acquire_windows_hold_against_a_timing`
/// (a stopped keeper, given up on after 2 s). (A first version waited for that
/// expiry here; its break came back only 7.4 s after the suspend, the keeper's
/// 5 s end included, too close to the 8 s bound to tell apart under load.)
///
/// Mutation (2026-11-23): `go`'s check on wall time again (`awake_us` plus
/// `awake_slept` seconds) -> it had already given up when the keeper went on
/// (red); restored, green.
#[test]
fn cdo_slot_go_survives_a_host_suspend() {
    let s = Slot::new();
    let reading = s.0.path().join("suspended");
    std::fs::write(&reading, "100").unwrap();
    let reading_s = reading.to_str().unwrap();
    let mut held = Reap(
        s.cmd(
            "A",
            &["acquire", "lane", "stopped"],
            &[
                ("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "60"),
                ("CDO_SLOT_LOCK_WAIT_S", "2"),
                ("CDO_HOST_SUSPENDED_FILE", reading_s),
            ],
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    s.wait_paused();
    let k = keepers(&s, b"_keep\0hold\0");
    assert_eq!(k.len(), 1, "precondition: one hold keeper");
    // SAFETY: SIGSTOP to this test's own hold keeper.
    unsafe { libc::kill(k[0], libc::SIGSTOP) };
    s.resume();
    until("the go file", &|| {
        std::fs::read_dir(s.dir())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("go."))
    });
    std::fs::write(&reading, "110").unwrap();
    let slept_at = std::time::Instant::now();
    let said = "cdo-slot: go: the host slept 10 s during this wait: it goes on that much longer";
    let mut err = String::new();
    let mut waiting_at_5s = None;
    {
        use std::io::BufRead;
        let lines = std::io::BufReader::new(held.0.stderr.take().unwrap()).lines();
        for line in lines {
            let line = line.unwrap();
            if line.contains(said) && waiting_at_5s.is_none() {
                // Past the 2 s wall deadline, inside the ~12 s awake one.
                let at = std::time::Duration::from_secs(5);
                std::thread::sleep(at.saturating_sub(slept_at.elapsed()));
                waiting_at_5s = Some(held.0.try_wait().unwrap().is_none());
                // SAFETY: SIGCONT to this test's own hold keeper.
                unsafe { libc::kill(k[0], libc::SIGCONT) };
            }
            err.push_str(&line);
            err.push('\n');
        }
    }
    let code = held.0.wait().unwrap().code();
    assert_eq!(err.matches(said).count(), 1, "said once: {err}");
    assert_eq!(waiting_at_5s, Some(true), "gave up within 5 s: {err}");
    assert_eq!(code, Some(0), "the go was refused: {err}");
    assert_eq!(s.probe(), "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// A folder of links to the real scripts named in `with`, for a cdo-slot run
/// from there: plus, with `stub`, a bash `host-suspended` of that body (a clock
/// that fails, a slow one, an old one), so no test hook reaches the run. A
/// script left out of `with` is missing there (a partial copy).
fn link_folder(s: &Slot, with: &[&str], stub: Option<&str>) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = s.0.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    for f in with {
        std::os::unix::fs::symlink(real.join(f), bin.join(f)).unwrap();
    }
    if let Some(body) = stub {
        let path = bin.join("host-suspended");
        std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

/// ⟨TLS-105 review r1⟩ cdo-slot loads scripts/awake-clock only for a wait with
/// a deadline (sol P1, Fable 2). A copy without it still answers `probe` and
/// `status` (the guard's probe: one that failed would let work run beside a
/// timing) and `release`; an `acquire` says the helper is missing and takes
/// nothing.
///
/// Mutation (2026-11-23): the helper sourced at the top again (as in e0d333e8)
/// -> `probe` from the copy fails (red); restored, green.
#[test]
fn cdo_slot_without_its_clock_helper_still_probes() {
    let s = Slot::new();
    let copy = link_folder(&s, &["cdo-slot", "host-suspended"], None).join("cdo-slot");
    let run = |session: &str, args: &[&str]| {
        let out = s.cmd_at(&copy, session, args, &[]).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    assert_eq!(run("P", &["status"]), (Some(0), "free\n".into()));
    let (code, text) = run("P", &["probe"]);
    assert_eq!(
        (code, text.lines().next()),
        (Some(0), Some("held=0 own=0 timed=0")),
        "{text}"
    );
    let (code, text) = run("A", &["acquire", "lane", "no helper"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("awake-clock is missing"), "{text}");
    assert!(text.contains("nothing was taken"), "{text}");
    assert_eq!(s.probe(), "held=0 own=0 timed=0", "it took nothing");
    // A hold taken by the full scripts: the copy sees it and releases it.
    assert_eq!(s.run("A", &["acquire", "lane", "full"], &[]).0, Some(0));
    let (code, text) = run("P", &["probe"]);
    assert_eq!(
        (code, text.lines().next()),
        (Some(0), Some("held=1 own=0 timed=0")),
        "{text}"
    );
    let (code, text) = run("A", &["release"]);
    assert_eq!(code, Some(0), "{text}");
    until("released", &|| s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-105 review r1, Fable 1⟩ A clock that stops reading does not make a wait
/// endless. `host-suspended` reads once (the wait's start), then fails: the
/// wait keeps the last awake time for two failed reads, falls back to wall time
/// from the last good reading at the third, says so once, and gives up.
///
/// Mutation (2026-11-23): the fall back dropped (the third failure kept the
/// last awake time like the first two) -> the wait never ends (the watchdog
/// kills it, red; was "still waiting after 20 s" before TLS-150); restored,
/// green.
#[test]
fn cdo_slot_a_clock_that_stops_reading_falls_back_to_wall_time() {
    let s = Slot::new();
    let real = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");
    let bin = link_folder(
        &s,
        &["cdo-slot", "awake-clock", "mem-floor"],
        Some(&format!(
            "d=$(dirname \"$0\")\n[[ -e \"$d/read-once\" ]] && exit 1\n: >\"$d/read-once\"\nexec '{real}' \"$@\""
        )),
    );
    assert_eq!(s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
    let mut b = Reap(
        s.cmd_at(
            &bin.join("cdo-slot"),
            "B",
            &["acquire", "b", "late", "--wait", "--timeout", "2"],
            &[],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    // An endless wait (the break) is killed by the slot's watchdog: no exit 1
    // (TLS-150: no clock bound).
    let code = b.0.wait().unwrap().code();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut b.0.stdout.take().unwrap(), &mut text).unwrap();
    std::io::Read::read_to_string(&mut b.0.stderr.take().unwrap(), &mut text).unwrap();
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not taken after 2 s"), "{text}");
    let said =
        "cdo-slot: --timeout: the awake clock failed 3 reads in a row: this wait counts wall time";
    assert_eq!(text.matches(said).count(), 1, "{text}");
}

/// `acquire <args>` from the cdo-slot at `script` as session B, run to its end
/// or killed after [`HANG`]; (exit, stdout + stderr, ended in time, seconds
/// from before its start to its end).
fn run_bounded(
    s: &Slot,
    script: &std::path::Path,
    args: &[&str],
) -> (Option<i32>, String, bool, std::time::Duration) {
    run_bounded_as(s, script, "B", args)
}

/// [`run_bounded`] as session `session`.
fn run_bounded_as(
    s: &Slot,
    script: &std::path::Path,
    session: &str,
    args: &[&str],
) -> (Option<i32>, String, bool, std::time::Duration) {
    let limit = HANG;
    let spawned = std::time::Instant::now();
    let mut b = Reap(
        s.cmd_at(script, session, args, &[])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let started = std::time::Instant::now();
    let (code, in_time) = loop {
        if let Some(st) = b.0.try_wait().unwrap() {
            break (st.code(), true);
        }
        if started.elapsed() >= limit {
            b.0.kill().unwrap();
            // Its children too (a hung stand-in clock keeps the output open).
            kill_users(&s.dir());
            break (b.0.wait().unwrap().code(), false);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let took = spawned.elapsed();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut b.0.stdout.take().unwrap(), &mut text).unwrap();
    std::io::Read::read_to_string(&mut b.0.stderr.take().unwrap(), &mut text).unwrap();
    (code, text, in_time, took)
}

/// ⟨TLS-105 review r2, sol⟩ The fall back to wall time is anchored to the wall
/// clock read AFTER the last good clock reading, so a suspend inside that
/// reading is not charged to the wait. The stand-in clock's second read takes
/// 4 s (under the reads' 5 s cut) in which the host "sleeps" (the suspended
/// reading 100 -> 104, so awake time does not move), then every read fails.
/// With a 6 s timeout the wait falls back at the fifth read, about 7 s of wall
/// time in, of which 4 s were the suspend: it must give up only after 6 s of
/// awake time, so at least 10 s of wall time after its start (the bug gave up
/// at the fifth read, ~7 s). A first version counted reads (at least 6), which
/// a loaded host broke: its slow iterations rightly used up the awake time by
/// the fifth read (a full suite's run). Load only makes this wait longer.
///
/// Mutation (2026-11-23): the wall clock read before the clocks again (as in
/// 4b059aa6) -> gave up at the fifth read (red); restored, green. Measure
/// changed to the time: re-proved, red (gave up 7.6 s after its start);
/// restored, green.
#[test]
fn cdo_slot_fall_back_does_not_charge_a_suspend_in_the_last_good_read() {
    let s = Slot::new();
    let real = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");
    let bin = link_folder(
        &s,
        &["cdo-slot", "awake-clock", "mem-floor"],
        Some(&format!(
            "d=$(dirname \"$0\")\nexport CDO_HOST_SUSPENDED_FILE=\"$d/suspended\"\n\
             if [[ \"$1\" == --clocks ]]; then\n\
               n=$(( $(cat \"$d/n\" 2>/dev/null || echo 0) + 1 )); echo $n > \"$d/n\"\n\
               case $n in 1) ;; 2) sleep 4; echo 104 >\"$d/suspended\" ;; *) exit 1 ;; esac\n\
             fi\n\
             exec '{real}' \"$@\""
        )),
    );
    std::fs::write(bin.join("suspended"), "100").unwrap();
    assert_eq!(s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
    let (code, text, in_time, took) = run_bounded(
        &s,
        &bin.join("cdo-slot"),
        &["acquire", "b", "late", "--wait", "--timeout", "6"],
    );
    assert!(in_time, "never gave up: {text}");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not taken after 6 s"), "{text}");
    assert!(
        text.contains("the host slept 4 s during this wait: it goes on that much longer"),
        "precondition: the suspend was in the last good read: {text}"
    );
    assert!(
        text.contains("the awake clock failed 3 reads in a row"),
        "precondition: it fell back: {text}"
    );
    assert!(
        took >= std::time::Duration::from_millis(9500),
        "gave up {took:?} after its start: the suspend in the last good read was charged to the wait: {text}"
    );
}

/// ⟨TLS-105 review r2, sol⟩ A clock read that hangs is a failed read: each is
/// cut after 5 s (`timeout -k 1 5`), so after three the wait falls back to wall
/// time and gives up, instead of hanging with the clock. Review r3 (sol): the
/// hung read ignores TERM, so only the KILL a second later ends it.
///
/// Mutation (2026-11-23): the `timeout 5` dropped -> still waiting after 40 s
/// (red); restored, green. Review r3: the `-k 1` dropped (TERM only, which
/// the read ignores) -> still waiting after 40 s (red); restored, green.
/// (TLS-150: the bound is now [`HANG`], below the stand-in's 600 s hang.)
#[test]
fn cdo_slot_a_clock_read_that_hangs_is_a_failed_read() {
    let s = Slot::new();
    let real = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");
    let bin = link_folder(
        &s,
        &["cdo-slot", "awake-clock", "mem-floor"],
        Some(&format!(
            "d=$(dirname \"$0\")\n\
             if [[ \"$1\" == --clocks && -e \"$d/read-once\" ]]; then trap '' TERM; exec sleep 600; fi\n\
             [[ \"$1\" == --clocks ]] && : >\"$d/read-once\"\n\
             exec '{real}' \"$@\""
        )),
    );
    assert_eq!(s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
    let (code, text, in_time, _) = run_bounded(
        &s,
        &bin.join("cdo-slot"),
        &["acquire", "b", "late", "--wait", "--timeout", "2"],
    );
    assert!(
        in_time,
        "still waiting after {HANG:?}: a hung clock read hung the wait: {text}"
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not taken after 2 s"), "{text}");
    let said = "the awake clock failed 3 reads in a row";
    assert_eq!(text.matches(said).count(), 1, "{text}");
}

/// ⟨TLS-105 review r3, sol⟩ cdo-slot's plain suspended reading (`status` and
/// `probe` print it for a hold; an acquire's waiting line too) is cut like the
/// clock reads: a stand-in whose plain read hangs and ignores TERM (its
/// `--clocks` read works) leaves `probe` and `status` answering within 20 s
/// (the guard's probe: one that hung would let work run), and `acquire
/// --timeout 2` giving up within 20 s.
///
/// Mutation (2026-11-23): `host_suspended` without its `timeout -k 1 5` ->
/// `probe` still running after 20 s (red); restored, green.
#[test]
fn cdo_slot_a_plain_suspended_read_that_hangs_is_cut() {
    let s = Slot::new();
    let real = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");
    let bin = link_folder(
        &s,
        &["cdo-slot", "awake-clock", "mem-floor"],
        Some(&format!(
            "[[ \"$1\" == --clocks ]] || {{ trap '' TERM; exec sleep 600; }}\nexec '{real}' \"$@\""
        )),
    );
    let copy = bin.join("cdo-slot");
    // A hold whose description reads the suspended seconds.
    assert_eq!(s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
    let (code, text, in_time, _) = run_bounded_as(&s, &copy, "P", &["probe"]);
    assert!(in_time, "probe still running after {HANG:?}: {text}");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("held=1 own=0 timed=0"), "{text}");
    let (code, text, in_time, _) = run_bounded_as(&s, &copy, "P", &["status"]);
    assert!(in_time, "status still running after {HANG:?}: {text}");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("held by a (hold)"), "{text}");
    let (code, text, in_time, _) = run_bounded_as(
        &s,
        &copy,
        "B",
        &["acquire", "b", "late", "--wait", "--timeout", "2"],
    );
    assert!(in_time, "acquire still waiting after {HANG:?}: {text}");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not taken after 2 s"), "{text}");
}

/// ⟨TLS-105 review r1⟩ The keeper took its go while the clocks were read at the
/// deadline (sol P2, Fable 5): that is a go, not a stopped keeper. The keeper
/// is stopped; at go's first deadline read, the stand-in `host-suspended`
/// lets it go on and waits until it has taken the go, then answers (real
/// clocks: past the 1 s deadline). The acquire takes the hold (exit 0).
///
/// Mutation (2026-11-23): the go file's second check on expiry dropped -> the
/// acquire refuses the go and ends the keeper, exit 1 (red); restored, green.
#[test]
fn cdo_slot_go_taken_during_the_deadline_read_is_a_go() {
    let s = Slot::new();
    let real = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");
    let slot = s.dir();
    let stub = format!(
        "d=$(dirname \"$0\")\n\
         if [[ -e \"$d/cont\" ]]; then\n\
           p=$(<\"$d/cont\"); rm -f \"$d/cont\"; kill -CONT \"$p\"\n\
           for i in $(seq 400); do compgen -G '{}/go.*' >/dev/null || break; sleep 0.05; done\n\
         fi\n\
         exec '{real}' \"$@\"",
        slot.display()
    );
    let bin = link_folder(&s, &["cdo-slot", "awake-clock", "mem-floor"], Some(&stub));
    let mut held = Reap(
        s.cmd_at(
            &bin.join("cdo-slot"),
            "A",
            &["acquire", "lane", "ack"],
            &[
                ("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "60"),
                ("CDO_SLOT_LOCK_WAIT_S", "1"),
            ],
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    s.wait_paused();
    let k = keepers(&s, b"_keep\0hold\0");
    assert_eq!(k.len(), 1, "precondition: one hold keeper");
    // SAFETY: SIGSTOP to this test's own hold keeper.
    unsafe { libc::kill(k[0], libc::SIGSTOP) };
    s.resume();
    // After go's first clock read (its start), before its deadline read.
    until("the go file", &|| {
        std::fs::read_dir(&slot)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("go."))
    });
    std::fs::write(bin.join("cont"), k[0].to_string()).unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut held.0.stderr.take().unwrap(), &mut err).unwrap();
    let code = held.0.wait().unwrap().code();
    assert!(
        !bin.join("cont").exists(),
        "precondition: the deadline read let the keeper go on"
    );
    assert_eq!(code, Some(0), "an acknowledged go was refused: {err}");
    assert_eq!(s.probe(), "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-105 review r1, sol P4⟩ An old `host-suspended` (the suspended seconds
/// only, no `--clocks` fields) leaves the wait on wall time: a suspend is then
/// counted in the wait, and the line says so instead of "it goes on that much
/// longer". (Wording only: no discrimination proof, by the owner's rule.)
#[test]
fn cdo_slot_an_old_clock_says_the_wall_clock_counts_the_suspend() {
    let s = Slot::new();
    let bin = link_folder(
        &s,
        &["cdo-slot", "awake-clock", "mem-floor"],
        Some("cat \"$(dirname \"$0\")/suspended\""),
    );
    let reading = bin.join("suspended");
    std::fs::write(&reading, "100").unwrap();
    assert_eq!(s.run("A", &["acquire", "a", "hold"], &[]).0, Some(0));
    let mut b = Reap(
        s.cmd_at(
            &bin.join("cdo-slot"),
            "B",
            &["acquire", "b", "late", "--wait", "--timeout", "3"],
            &[],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    let mut text = String::new();
    {
        use std::io::BufRead;
        let lines = std::io::BufReader::new(b.0.stdout.take().unwrap()).lines();
        for line in lines {
            let line = line.unwrap();
            if line.contains("waiting: held by a (hold)") {
                std::fs::write(&reading, "110").unwrap();
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    std::io::Read::read_to_string(&mut b.0.stderr.take().unwrap(), &mut text).unwrap();
    assert_eq!(b.0.wait().unwrap().code(), Some(1), "{text}");
    let said = "cdo-slot: --timeout: the host slept 10 s during this wait: the wall clock counts it in this wait (no awake clock)";
    assert_eq!(text.matches(said).count(), 1, "{text}");
    assert!(!text.contains("goes on that much longer"), "{text}");
}

/// ⟨TLS-89⟩ The build scripts a timing waits for, and the grace wait:
/// - Review r1 (Fable): a build SCRIPT between its cargo steps (no build-named
///   process) counts; review r1 (sol): run with an option operand before it
///   (`bash -o pipefail <script>`).
/// - Review r2 (sol): a python build driver with an attached option value
///   holding an `m` (`-Xfrozen_modules=off`: no `-m` option) counts.
/// - The grace wait (owner decision 2026-11-19): a build that starts during
///   the first CDO_SLOT_TIMED_GRACE_S seconds after the timing lock was taken
///   (one the guard allowed a moment before) is still waited for.
///
/// Mutations: `script_builds` dropped from `foreign_builds` -> the run starts
/// beside the script (red); the `-o`/`-O` operand skip dropped from
/// `script_operand` -> missed (red); the word-wide `*[cm]*` check put back ->
/// the driver is missed (red). (2026-11-19) the grace counting made `break` on
/// the first empty scan -> the late build is missed and the timing starts (red).
#[test]
fn cdo_slot_timed_waits_for_build_scripts_and_late_builds() {
    let s = Slot::new();
    let fake_name = format!("t89g{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let names = ("CDO_SLOT_BUILD_NAMES", fake_name.as_str());

    let script_name = format!("ci-steps-t89-{}", std::process::id());
    let script = s.0.path().join(&script_name);
    std::fs::write(&script, "sleep 600\ntrue\n").unwrap();
    let sb = stand_in(
        &s,
        "bash",
        &["-o".as_ref(), "pipefail".as_ref(), script.as_os_str()],
    );
    let (code, text) = s.run(
        "A",
        &["run", "lane", "timing", "--timed", "--", "true"],
        &[
            names,
            ("CDO_SLOT_BUILD_SCRIPTS", script_name.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "2"),
        ],
    );
    assert_eq!(
        code,
        Some(6),
        "the timing started beside a build script: {text}"
    );
    assert!(
        text.contains(&format!("PID {} ({script_name})", sb.id())),
        "{text}"
    );
    drop(sb);

    let py_name = format!("check-goldens-t89-{}", std::process::id());
    let py = s.0.path().join(&py_name);
    std::fs::write(&py, "import time\ntime.sleep(600)\n").unwrap();
    let pb = stand_in(
        &s,
        "python3",
        &["-Xfrozen_modules=off".as_ref(), py.as_os_str()],
    );
    let (code, text) = s.run(
        "A",
        &["run", "lane", "timing", "--timed", "--", "true"],
        &[
            names,
            ("CDO_SLOT_BUILD_SCRIPTS", py_name.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "2"),
        ],
    );
    assert_eq!(
        code,
        Some(6),
        "the timing started beside a python driver: {text}"
    );
    assert!(
        text.contains(&format!("PID {} ({py_name})", pb.id())),
        "{text}"
    );
    drop(pb);

    // The grace wait: the build starts 1 s after the timing lock is taken. The
    // timed command sleeps first, so a timing that started without waiting is
    // still seen holding its lock (and is caught by the assertion, not by the
    // precondition).
    let ran = s.0.path().join("ran");
    let timed_cmd = format!("sleep 2; touch {}", ran.display());
    let mut timing = s.cmd(
        "A",
        &[
            "run", "lane", "grace", "--timed", "--", "bash", "-c", &timed_cmd,
        ],
        // The GRACE hook holds the timing right after its first empty scan
        // (inside the grace) until the late build runs; a fixed 1 s sleep
        // could outlast a 3 s grace on a loaded host (TLS-102's audit).
        &[
            names,
            ("CDO_SLOT_TIMED_GRACE_S", "3"),
            ("CDO_SLOT_TIMED_WAIT_S", "6"),
            ("CDO_SLOT_TEST_PAUSE_GRACE_S", "60"),
        ],
    );
    let mut timing = Reap(
        timing
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    s.wait_paused();
    let late = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    until("the late build runs", &|| {
        std::path::Path::new(&format!("/proc/{}", late.id())).exists()
    });
    s.resume();
    let code = timing.0.wait().unwrap().code();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut timing.0.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(
        code,
        Some(6),
        "the timing started beside a late build: {err}"
    );
    assert!(err.contains(&format!("PID {}", late.id())), "{err}");
    assert!(!ran.exists());
}

/// ⟨TLS-431⟩ A build script that said `quiet wait` does not hold up a timing, recorded
/// entry or not. One with no mark does, and so does one that said `quiet on` and runs a
/// plain Python step (its command line is all that shows it), one that ended its wait, and
/// one whose mark names another process of the same PID.
///
/// Mutations, each red, restored, green: `only_waits` always false -> the waiting script
/// holds the timing up; it accepts any mark -> the `quiet on` script is missed; it reads
/// any mark of the PID, or does not compare the start time in it -> the old marks hide the
/// script; `quiet off` removing nothing -> the script that ended its wait is missed.
#[test]
fn cdo_slot_timed_skips_only_a_build_script_that_waits() {
    let s = Slot::new();
    let name = format!("ci-steps-t431-{}", std::process::id());
    let script = s.0.path().join(&name);
    let ready = s.0.path().join("ready");
    let start =
        "st=$(awk '{print $22}' /proc/$$/stat); q=\"$CDO_SLOT_DIR/quiet\"; mkdir -p \"$q\";";
    let quiet = |mode: &str| format!("bash '{SLOT}' quiet {mode} || exit 9;");
    for (what, says, waits) in [
        ("no mark", String::new(), false),
        ("quiet wait", quiet("wait"), true),
        (
            "a recorded entry's quiet wait",
            format!("{RECORD_SELF} {}", quiet("wait")),
            true,
        ),
        (
            "quiet on, with a Python step",
            format!(
                "{RECORD_SELF} {} python3 -c 'import time; time.sleep(600)' &",
                quiet("on")
            ),
            false,
        ),
        ("quiet wait, then off", quiet("wait") + &quiet("off"), false),
        (
            "an older process's mark",
            format!("{start} echo \"$$ $((st - 1)) wait\" >\"$q/$$.$((st - 1))\";"),
            false,
        ),
        (
            "a mark that names another start time",
            format!("{start} echo \"$$ $((st - 1)) wait\" >\"$q/$$.$st\";"),
            false,
        ),
    ] {
        let _ = std::fs::remove_file(&ready);
        let body = format!("{says}\ntouch '{}'\nsleep 600\ntrue\n", ready.display());
        std::fs::write(&script, body).unwrap();
        let run = stand_in(&s, "bash", &[script.as_os_str()]);
        until(what, &|| ready.exists());
        let (code, text) = s.run(
            "A",
            &["run", "lane", "timing", "--timed", "--", "true"],
            &[
                ("CDO_SLOT_BUILD_SCRIPTS", name.as_str()),
                ("CDO_SLOT_TIMED_WAIT_S", "2"),
            ],
        );
        assert_eq!(code, Some(if waits { 0 } else { 6 }), "{what}: {text}");
        let counted = text.contains(&format!("PID {} ({name})", run.id()));
        assert_eq!(counted, !waits, "{what}: {text}");
    }
}

/// ⟨TLS-89⟩ Timings by `acquire --bind --timed`, in a hold taken by hand:
/// - A timing ends with its bound process; the hold stays.
/// - One timing at a time (TLS-135 review r8, replacing TLS-89's "a second
///   timing in that hold waits for a build too"): a second timing is refused
///   at once while the first runs, and starts once it ended; a refused `acquire
///   --bind --timed` with no session or token frees the slot it took.
/// - Review r1 (sol): the hold it shares is released while it waits for a
///   build -> refused once the build ends, never a start with no hold.
/// - A hold released while a timing in it runs leaves the timing on, and no
///   other session can take the slot until the timing ends (owner decision
///   2026-11-19: a timing keeps every new hold out).
/// - Review r3/r4 (sol): the hold it took or shared is replaced in the window
///   right after the acquire (the test hook pauses there) -> refused, and the
///   replacement is left alone and untimed.
/// - Review r3/r4 (sol): a second timing bound to the SAME process (a retry)
///   leaves the first timing on and takes none (since TLS-135 r10: that
///   process owns the timing by binding, and is told "already timed ... a
///   duplicate request", exit 4, before it waits for any hold).
/// - Review r5 (sol): a timing that TOOK the slot waits for a build; a
///   token-sharing timing is refused at once (TLS-135 r8), and the taker,
///   refused for its build, frees the slot.
/// - A `run`'s hold is not released by `release`: it ends with the run.
///
/// Mutations (2026-11-19): the hold probe after the drain dropped -> the
/// released hold's timing starts (red); the `timed_now` check dropped from
/// `acquire` -> B takes the slot beside the timing (red); `refuse` ending
/// every timing keeper instead of its own -> the retry's timing ends (red; a
/// break that needs two timings at once, which TLS-135 r8 no longer allows).
/// Each restored, green. (2026-11-18): the refused acquire's keeper end
/// dropped -> the slot stays held (red). (TLS-135 r8) the gate's check
/// dropped -> the second timing beside the first exits 4 (red). (TLS-135 r10)
/// the binding owner dropped from `timing_scan` -> the retry bound to the same
/// process is refused as foreign (exit 6, red); restored, green.
#[test]
fn cdo_slot_timings_in_a_hand_hold() {
    let s = Slot::new();
    let fake_name = format!("t89h{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let names = ("CDO_SLOT_BUILD_NAMES", fake_name.as_str());
    let build = || stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let timed_line = || s.run("B", &["status"], &[]).1;

    // A timing ends with its bound process; the hold stays.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let timing = sleeper();
    let tpid = timing.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "measure", "--bind", &tpid, "--timed"],
        &[names],
    );
    assert_eq!(code, Some(4), "shared: {text}");
    assert!(timed_line().contains("timed by lane since"));
    drop(timing);
    until("the timing ended with its process", &|| {
        s.probe() == "held=1 own=0 timed=0"
    });

    // One timing at a time (TLS-135 review r8): a second one is refused at
    // once while the first runs, and starts once it ended.
    let t1 = sleeper();
    let t2 = sleeper();
    let (t1pid, t2pid) = (t1.id().to_string(), t2.id().to_string());
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "first", "--bind", &t1pid, "--timed"],
        &[names],
    );
    assert_eq!(code, Some(4), "{text}");
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "second", "--bind", &t2pid, "--timed"],
        &[names],
    );
    assert_eq!(code, Some(6), "a second timing beside the first: {text}");
    assert!(
        text.contains("refused: another timing runs in this slot"),
        "{text}"
    );
    assert!(
        timed_line().contains("(first)"),
        "the refusal ended the first"
    );
    drop(t1);
    until("the first timing ended", &|| {
        s.probe() == "held=1 own=0 timed=0"
    });
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "second", "--bind", &t2pid, "--timed"],
        &[names],
    );
    assert_eq!(code, Some(4), "{text}");
    drop(t2);
    until("no timing", &|| s.probe() == "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));

    // A refused `acquire --bind --timed` (no session, no token) frees what it took.
    let b3 = build();
    let t3 = sleeper();
    let t3pid = t3.id().to_string();
    let (code, text) = s.run(
        "",
        &["acquire", "cron", "measure", "--bind", &t3pid, "--timed"],
        &[names, ("CDO_SLOT_TIMED_WAIT_S", "1")],
    );
    assert_eq!(code, Some(6), "{text}");
    assert_eq!(
        s.run("B", &["status"], &[]),
        (Some(0), "free\n".into()),
        "the refused acquire kept the slot"
    );
    drop(t3);

    // The hold it shares ends while it waits for a build.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t4 = sleeper();
    let t4pid = t4.id().to_string();
    let mut waiting = s.bg(
        "A",
        &["acquire", "lane", "drained", "--bind", &t4pid, "--timed"],
        // HANG, not 60 s (TLS-150): the drain must outlast the steps below.
        &[names, ("CDO_SLOT_TIMED_WAIT_S", "300")],
    );
    until("the timing waits", &|| s.probe().ends_with("timed=1"));
    // A draining timing is a running one to release (TLS-370).
    let (code, text) = s.run("A", &["release"], &[]);
    assert_eq!(code, Some(6), "released under a draining timing: {text}");
    assert!(text.contains("a timing runs in this hold"), "{text}");
    end_hold_by_its_keeper(&s, "A");
    // A timing keeps every new hold out, its own hold gone or not.
    let (code, text) = s.run("B", &["acquire", "other", "beside"], &[]);
    assert_eq!(code, Some(1), "a hold was taken beside a timing: {text}");
    assert!(text.contains("a timing runs"), "{text}");
    drop(b3);
    assert_eq!(
        waiting.0.wait().unwrap().code(),
        Some(6),
        "a timing started after its hold ended"
    );
    assert_eq!(s.run("B", &["status"], &[]), (Some(0), "free\n".into()));
    drop(t4);

    // The hold it shared is replaced in the window right after the acquire.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t5 = sleeper();
    let t5pid = t5.id().to_string();
    let mut window = s.bg(
        "A",
        &["acquire", "lane", "window", "--bind", &t5pid, "--timed"],
        &[names, ("CDO_SLOT_TEST_PAUSE_ACQUIRED_S", "60")],
    );
    s.wait_paused();
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert_eq!(
        s.run("B", &["acquire", "other", "replacement"], &[]).0,
        Some(0)
    );
    s.resume();
    assert_eq!(window.0.wait().unwrap().code(), Some(6));
    let (_, text) = s.run("D", &["status"], &[]);
    assert!(
        text.contains("held by other (replacement)") && !text.contains("timed by"),
        "the refused timing touched another session's hold: {text}"
    );
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
    drop(t5);

    // A retry bound to the same process (its owner by binding) takes no second
    // timing and leaves the first on: "already timed", a duplicate.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t7 = sleeper();
    let t7pid = t7.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "kept", "--bind", &t7pid, "--timed"],
        &[names],
    );
    assert_eq!(code, Some(4), "{text}");
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "refused", "--bind", &t7pid, "--timed"],
        &[names],
    );
    assert_eq!(code, Some(4), "{text}");
    assert!(
        text.contains("already timed") && text.contains("a duplicate request"),
        "{text}"
    );
    let text = timed_line();
    assert!(
        text.contains("(kept)") && !text.contains("(refused)"),
        "{text}"
    );
    drop(t7);
    until("no timing", &|| s.probe() == "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));

    // A timing that TOOK the slot and waits for a build: a token-sharing
    // timing is refused at once (one timing at a time), and the taker, refused
    // for its build, frees the slot.
    let t11 = sleeper();
    let t12 = sleeper();
    let (t11pid, t12pid) = (t11.id().to_string(), t12.id().to_string());
    let b11 = build();
    let mut taker = s.bg(
        "A",
        &["acquire", "lane", "taker", "--bind", &t11pid, "--timed"],
        &[
            names,
            ("CDO_SLOT_TIMED_WAIT_S", "1"),
            ("CDO_SLOT_TEST_PAUSE_REFUSE_S", "60"),
            ("CDO_SLOT_TOKEN", "tls89-shared"),
        ],
    );
    s.wait_paused();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "sharer", "--bind", &t12pid, "--timed"],
        &[names, ("CDO_SLOT_TOKEN", "tls89-shared")],
    );
    assert_eq!(code, Some(6), "{text}");
    drop(b11);
    s.resume();
    assert_eq!(taker.0.wait().unwrap().code(), Some(6));
    drop(t12);
    drop(t11);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");

    // A `run`'s hold is the run's: `release` refuses it. The hold lock is taken
    // (`held=1`) a moment before the run writes its status (TLS-92's landing:
    // a `release` in that moment refused, honestly, with "its holder is still
    // writing its status", and the test expected "taken by a run"). The
    // PUBLISH hook holds that moment open until the test resumes it (TLS-135:
    // it was a fixed 2 s, which a loaded host's `release` could outlast): a
    // `release` inside it refuses and ends nothing; the test then waits for the
    // published status, not for `held=1`.
    // Mutation (2026-11-19): the wait for the published status dropped (the
    // second `release` goes in the same moment) -> "still writing its status"
    // instead of "taken by a run" (red); restored, green.
    let mut running = s.bg(
        "E",
        &["run", "lane", "took", "--", "sleep", "600"],
        &[("CDO_SLOT_TEST_PAUSE_PUBLISH_S", "60")],
    );
    s.wait_paused();
    let (code, text) = s.run("E", &["release"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("still writing its status"), "{text}");
    assert!(
        s.probe().starts_with("held=1"),
        "a refused release ended the hold"
    );
    s.resume();
    until("the run's status is published", &|| {
        s.run("D", &["status"], &[])
            .1
            .contains("held by lane (took)")
    });
    let (code, text) = s.run("E", &["release"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("taken by a run"), "{text}");
    running.0.kill().unwrap();
}

/// ⟨TLS-89 review r7, sol⟩ The two acquire-side windows:
/// - A hold taken in the window after the acquire's checks: B's keeper pauses
///   before the hold lock (CDO_SLOT_TEST_PAUSE_TAKE_S) while A takes a hold,
///   starts a timing in it and releases the hold, the timing still on. B must
///   not take the slot beside that timing.
/// - A timing keeper killed after it took its locks and before its go (the
///   CDO_SLOT_TEST_PAUSE_GO_S hook pauses the acquire there): the acquire must
///   not report a timing it no longer has (exit 6), and frees the slot it took.
///
/// Mutations (2026-11-19): the timing recheck under the hold lock dropped ->
/// B takes the slot beside the timing (red); `go` without the acknowledgement
/// (only `: >go.<id>`) -> the acquire reports success with no timing (red).
/// Each restored, green. Review r8 (2026-11-19): the timing probe after both
/// go's dropped -> the acquire whose timing keeper died between them exits 0
/// (red); `go`'s time bound dropped -> it waits for the stopped keeper past the
/// test's 20 s (red). Each restored, green. (The go file's creation check has
/// no proof: no test here can make that one write fail.)
#[test]
fn cdo_slot_acquire_windows_hold_against_a_timing() {
    let s = Slot::new();
    let mut b = s.bg(
        "B",
        &["acquire", "other", "late"],
        // Held until the test makes `resume` (60 s at most): a fixed 3 s pause
        // ended before the steps below under load (TLS-89's gate).
        &[("CDO_SLOT_TEST_PAUSE_TAKE_S", "60")],
    );
    s.wait_paused();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t = sleeper();
    let tpid = t.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "timing", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    end_hold_by_its_keeper(&s, "A");
    assert_eq!(s.probe(), "held=0 own=0 timed=1", "precondition");
    s.resume();
    assert_eq!(
        b.0.wait().unwrap().code(),
        Some(1),
        "a hold was taken beside a timing"
    );
    assert_eq!(s.probe(), "held=0 own=0 timed=1");
    drop(t);
    until("no timing", &|| s.probe() == "held=0 own=0 timed=0");

    let t = sleeper();
    let tpid = t.id().to_string();
    let mut timed = s.bg(
        "A",
        &["acquire", "lane", "orphaned", "--bind", &tpid, "--timed"],
        // KEEPER_FORK: each keeper keeps a subshell of itself until `fork-done`,
        // as a `$(...)` does for a moment: the count must still be one.
        // Mutation (2026-11-19): `keepers` without its parent check -> two
        // (red), the landing's failure; restored, green.
        &[
            ("CDO_SLOT_TEST_PAUSE_GO_S", "60"),
            ("CDO_SLOT_TEST_KEEPER_FORK", "1"),
        ],
    );
    s.wait_paused();
    let k = keepers(&s, b"_keep\0timed\0");
    std::fs::write(s.dir().join("fork-done"), "").unwrap();
    assert_eq!(k.len(), 1, "precondition: one timing keeper");
    // SAFETY: SIGKILL to this test's own timing keeper.
    unsafe { libc::kill(k[0], libc::SIGKILL) };
    s.resume();
    assert_eq!(
        timed.0.wait().unwrap().code(),
        Some(6),
        "the acquire reported a timing whose keeper was killed"
    );
    assert_eq!(s.probe(), "held=0 own=0 timed=0", "it freed what it took");
    drop(t);

    // Review r8 (sol): the timing keeper killed AFTER its go, while the acquire
    // gives the hold keeper its go (the HOLDGO hook pauses there): refused, and
    // the hold it took is freed.
    let t = sleeper();
    let tpid = t.id().to_string();
    let mut timed = s.bg(
        "A",
        &["acquire", "lane", "between", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "60")],
    );
    s.wait_paused();
    let k = keepers(&s, b"_keep\0timed\0");
    assert_eq!(k.len(), 1, "precondition: one timing keeper");
    // SAFETY: SIGKILL to this test's own timing keeper.
    unsafe { libc::kill(k[0], libc::SIGKILL) };
    s.resume();
    assert_eq!(
        timed.0.wait().unwrap().code(),
        Some(6),
        "the acquire reported a timing that ended before both go's"
    );
    until("it freed the hold", &|| s.probe() == "held=0 own=0 timed=0");
    drop(t);

    // Review r8 (sol): a hold keeper STOPPED before its go: the acquire gives up
    // after CDO_SLOT_LOCK_WAIT_S, ends the keeper and says nothing is held.
    // SCAN_ONCE: only the first keeper scan finds it, as when a later scan
    // missed it under load (TLS-102's stress run left it stopped and holding).
    // Mutation (2026-11-19): `end_keeper` trusting a fresh scan at each step
    // again -> the stopped keeper is never killed: "never: the stopped keeper
    // was ended" (red); restored, green.
    let mut held = s
        .cmd(
            "A",
            &["acquire", "lane", "stopped"],
            &[
                ("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "60"),
                ("CDO_SLOT_LOCK_WAIT_S", "2"),
                ("CDO_SLOT_TEST_SCAN_ONCE", "1"),
            ],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    s.wait_paused();
    let k = keepers(&s, b"_keep\0hold\0");
    assert_eq!(k.len(), 1, "precondition: one hold keeper");
    // SAFETY: SIGSTOP to this test's own hold keeper.
    unsafe { libc::kill(k[0], libc::SIGSTOP) };
    s.resume();
    // The break waits for ever, until the slot's watchdog kills it: no exit
    // (TLS-150: a 30 s bound failed under a landing's load).
    let code = held.wait().unwrap().code();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut held.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("nothing is held"), "{err}");
    until("the stopped keeper was ended", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });
}

/// ⟨TLS-89's landing⟩ `release` finds its keeper among every process that has
/// the hold's id file open, other ones included (a probe has it open for an
/// instant). The landing's full nextest run failed the queue test this way:
/// `D release` exited 1 when a probe listed after the keeper had the file
/// open, because `keepers_of`'s last `grep && echo` left status 1 and `set -e`
/// ended the script at `ps=$(keepers_of ...)`. Here a stand-in started after the
/// keeper (so listed after it) keeps the file open for the whole release.
///
/// Mutation (2026-11-19): `keepers_of` back to `grep -q ... && echo "$p"` ->
/// `release` exits 1 (red); restored, green.
#[test]
fn cdo_slot_release_ignores_other_openers_of_the_hold_file() {
    let s = Slot::new();
    assert_eq!(s.run("D", &["acquire", "d", "held"], &[]).0, Some(0));
    let status = std::fs::read_to_string(s.dir().join("status")).unwrap();
    let hid = status
        .lines()
        .find_map(|l| l.strip_prefix("hid="))
        .expect("the status names its hold id")
        .to_string();
    let file = s.dir().join("id").join(format!("hold.{hid}"));
    let opener = stand_in(
        &s,
        "bash",
        &[
            "-c".as_ref(),
            "exec 3<\"$0\"; sleep 600".as_ref(),
            file.as_os_str(),
        ],
    );
    let opener_pid = opener.id();
    until("the stand-in has the hold file open", &|| {
        std::fs::read_dir(format!("/proc/{opener_pid}/fd"))
            .map(|d| {
                d.flatten()
                    .any(|e| std::fs::read_link(e.path()).ok() == Some(file.clone()))
            })
            .unwrap_or(false)
    });
    let (code, text) = s.run("D", &["release"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(s.run("B", &["status"], &[]), (Some(0), "free\n".into()));
    drop(opener);
}

/// ⟨TLS-89's manual landing⟩ The real slot folder keeps what older versions
/// wrote: a `timed` FILE (TLS-89's first design kept a timing mark there), a
/// `meta` lock file, a status with no hold id. In it, cdo-gate's hold (`acquire
/// --wait --bind <its pid>`, its token exported) and cdo-speed's timed share
/// (`acquire --wait --bind <its pid> --timed`, the same token) must work: the
/// landing's speed phase got "--timed: the timing lock was not taken" (exit 5),
/// its keeper dead at `mkdir -p .../timed` on that file. And a folder the
/// timing cannot make is a refusal that names it, never a silent keeper death.
///
/// Mutations (2026-11-19): the timing folder named `timed` again -> the share
/// exits 5 (red); the `mkdir` check in `take_timed` dropped (the keeper dies
/// under `set -e`) -> the refusal names no folder, only the keeper's end (red).
/// Each restored, green.
#[test]
fn cdo_slot_works_in_a_folder_an_older_version_left() {
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    std::fs::write(
        s.dir().join("timed"),
        "owner=cdo-speed\nreason=cdo-speed timing\nsince=2026-11-18T02:36:11Z\npid=2141252\n",
    )
    .unwrap();
    std::fs::write(s.dir().join("meta"), "").unwrap();
    std::fs::write(
        s.dir().join("status"),
        "owner=old\nreason=x\nsince=2026-11-18T00:00:00Z\nsession=old\nholder_pid=1\ntoken=t\n",
    )
    .unwrap();
    let token = ("CDO_SLOT_TOKEN", "tls89-gate");
    let gate = sleeper();
    let gpid = gate.id().to_string();
    let (code, text) = s.run(
        "G",
        &["acquire", "cdo-gate", "cdo-gate", "--wait", "--bind", &gpid],
        &[token],
    );
    assert_eq!(code, Some(0), "{text}");
    let speed = sleeper();
    let spid = speed.id().to_string();
    let (code, text) = s.run(
        "G",
        &[
            "acquire",
            "cdo-speed",
            "cdo-speed timing",
            "--wait",
            "--bind",
            &spid,
            "--timed",
        ],
        &[token],
    );
    assert_eq!(
        code,
        Some(4),
        "the speed phase's timed share failed: {text}"
    );
    assert!(text.contains("timed by cdo-speed"), "{text}");
    assert_eq!(s.probe(), "held=1 own=0 timed=1");
    drop(speed);
    drop(gate);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");

    // The timing folder's name taken by a file (a slot of its own): a refusal
    // that names it.
    let s = Slot::new();
    std::fs::create_dir_all(s.dir()).unwrap();
    std::fs::write(s.dir().join("timings"), "").unwrap();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t = sleeper();
    let tpid = t.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "timing", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(5), "{text}");
    assert!(text.contains("cannot make the folders"), "{text}");
    assert_eq!(s.probe(), "held=1 own=0 timed=0", "nothing timed");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135⟩ A folder of links to the real gate scripts, with `ci-steps` linked
/// under a name no real process has (`ci-steps-t135-<pid>-<n>`, for
/// CDO_SLOT_BUILD_SCRIPTS), and a stub `cargo` first on PATH. The stub appends
/// `beside` to `<tmp>/cargo-log` while a timing of the test runs (`<tmp>/on`
/// exists, `<tmp>/off` does not), else `after`; with TLS135_LEAK set it also
/// leaves a `sleep 600` behind (an orphan once the gate ends); with TLS135_HOLD
/// set, `cargo fmt` (or `cargo <TLS135_HOLD_CMD>`) touches `<tmp>/<cmd>-running`
/// and waits until that file exists. Stub `tree-stamp`, `nextest-priority-check`, `python3`,
/// `check-ir-image`, `gate-env` and `gate-inert` let `ci-steps task` and `all` run, and stub
/// `rustup` and `x86_64-w64-mingw32-gcc` let `all`'s clippy-windows step run on any host
/// (TLS-250). Returns (folder, script name).
fn gate_folder(s: &Slot) -> (std::path::PathBuf, String) {
    use std::os::unix::fs::PermissionsExt;
    let bin = s.0.path().join("gate");
    std::fs::create_dir_all(&bin).unwrap();
    let real = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    // One name per folder: tests run side by side in one process, and a
    // timing's drain must not count another test's gate as its build.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("ci-steps-t135-{}-{n}", std::process::id());
    std::os::unix::fs::symlink(real.join("ci-steps"), bin.join(&name)).unwrap();
    for f in [
        "cdo-slot",
        "awake-clock",
        "mem-floor",
        "host-suspended",
        // TLS-190: host-suspended's window modes (ci-steps perf-bounds, all).
        "suspend_log.py",
        "build-entry",
        // TLS-308: build-entry's heal_target runs it.
        "target_heal.py",
        "check-goldens",
        "require-rttime",
    ] {
        std::os::unix::fs::symlink(real.join(f), bin.join(f)).unwrap();
    }
    // ⟨TLS-349⟩ The rest of cdo-slot's compared set.
    for f in slot_files() {
        if !bin.join(&f).exists() {
            std::os::unix::fs::symlink(real.join(&f), bin.join(&f)).unwrap();
        }
    }
    let t = s.0.path().display().to_string();
    let cargo = bin.join("cargo");
    std::fs::write(
        &cargo,
        format!(
            "#!/bin/bash\nprintf t135-cargo >/proc/$$/comm 2>/dev/null\n[ \"$2\" = --version ] && exit 0\n\
             if [ -n \"$TLS135_HOLD\" ] && [ \"$1\" = \"${{TLS135_HOLD_CMD:-fmt}}\" ]; then touch {t}/$1-running; {wait}; fi\n\
             if [ -e {t}/on ] && [ ! -e {t}/off ]; then echo beside; else echo after; fi >>{t}/cargo-log\n\
             [ -z \"$TLS135_LEAK\" ] || (sleep 600 </dev/null >/dev/null 2>&1 &)\n\
             [ \"$1\" != \"${{TLS325_FAIL%%:*}}\" ] || exit \"${{TLS325_FAIL##*:}}\"\n",
            wait = wait_for("$TLS135_HOLD")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (f, body) in [
        (
            "tree-stamp",
            format!("[ \"$1\" = --path ] && echo {t}/stamp || echo stamp"),
        ),
        ("nextest-priority-check", "exit 0".to_string()),
        // host-suspended's reader (suspend_log.py) and the build check. TLS-308:
        // target_heal.py's `resolve` names clean_env's throwaway target and
        // `hold` answers `unchecked` (it holds nothing), so no step builds
        // unresolved and no real folder is ever checked.
        (
            "python3",
            "case \"$2\" in resolve) echo \"$CARGO_TARGET_DIR\" ;; hold) echo unchecked ;; esac; exit 0"
                .to_string(),
        ),
        ("check-ir-image", "exit 0".to_string()),
        // `ci-steps task`'s locale step (TLS-141).
        ("check-parse-path-locale", "exit 0".to_string()),
        // `ci-steps task`'s and `all`'s gate-env and gate-inert steps (TLS-230).
        ("gate-env", "exit 0".to_string()),
        ("gate-inert", "exit 0".to_string()),
        // `all`'s clippy-windows step (TLS-240) checks the host's Windows target
        // and MinGW gcc; the GitHub runner has neither (TLS-250): stubs, so the
        // fixture never reads the host's toolchain.
        (
            "rustup",
            "[ \"$*\" = \"target list --installed\" ] && echo x86_64-pc-windows-gnu; exit 0"
                .to_string(),
        ),
        ("x86_64-w64-mingw32-gcc", "exit 0".to_string()),
    ] {
        std::fs::write(bin.join(f), format!("#!/bin/bash\n{body}\n")).unwrap();
        std::fs::set_permissions(bin.join(f), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (bin, name)
}

/// A new, empty log file opened for appending: stdout and an appending stderr
/// on the same file then never write over each other.
fn log_file(p: &std::path::Path) -> std::fs::File {
    std::fs::File::create(p).unwrap();
    std::fs::OpenOptions::new().append(true).open(p).unwrap()
}

/// `<wrap...> bash <gate>/<script> fmt` (its `cargo fmt` is the stub) as a
/// command of slot `s`, with BASE_ENV, the stub first on PATH, then `env`.
/// `script` may carry its own arguments after a space (`check-goldens --regen`);
/// then no `fmt` is added.
fn gate_cmd(
    s: &Slot,
    gate: &std::path::Path,
    script: &str,
    wrap: &[&std::ffi::OsStr],
    env: &[(&str, &str)],
) -> std::process::Command {
    let bash: &std::ffi::OsStr = "bash".as_ref();
    let (prog, pre) = wrap.split_first().unwrap_or((&bash, &[]));
    let mut cmd = scrubbed(std::process::Command::new(prog));
    cmd.args(pre);
    if !wrap.is_empty() {
        cmd.arg("bash");
    }
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut words = script.split(' ');
    cmd.arg(gate.join(words.next().unwrap()));
    let rest: Vec<&str> = words.collect();
    cmd.args(if rest.is_empty() { vec!["fmt"] } else { rest })
        .env("PATH", path)
        .env("CDO_SLOT_DIR", s.dir());
    for (k, v) in BASE_ENV.iter().chain(env) {
        cmd.env(k, v);
    }
    // ⟨TLS-322⟩ On x86-64: `all`, perf-bounds and a timed slot are refused elsewhere.
    crate::on_host(&mut cmd, "x86_64");
    cmd
}

/// A timing of slot `s` by `run --timed` as session A: it touches `<tmp>/on`,
/// waits until `<tmp>/end` exists, then touches `<tmp>/off`.
fn test_timing(s: &Slot, env: &[(&str, &str)]) -> Reap {
    let t = s.0.path().display().to_string();
    let body = format!(
        "touch {t}/on; {w}; touch {t}/off",
        w = wait_for(&format!("{t}/end"))
    );
    s.bg(
        "A",
        &[
            "run", "lane", "timing", "--timed", "--", "bash", "-c", &body,
        ],
        env,
    )
}

/// ⟨TLS-135⟩ The landing that failed on 2026-11-25: a gate queued behind a lock
/// (`flock <lock> bash scripts/ci-steps ...`) before a timed hold began passed
/// the guard then, and started its build when the lock came free, in the middle
/// of the timing. Now ci-steps (and check-goldens) check at their own start and
/// wait for the timing to end, saying so; the wait is bounded and refuses.
///
/// Reproduction and mutation (2026-11-25): `build_entry ci-steps` commented out
/// in ci-steps (the master behaviour) -> "the queued gate built beside the
/// timing", cargo-log `beside` (red); restored, green.
#[test]
fn cdo_slot_a_gate_queued_before_a_timing_waits_for_it() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let lock = t.join("task-gate.lock");
    let log = t.join("gate.log");
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let log_has = |w: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains(w)
    };

    // The earlier gate holds the lock; ours queues behind it.
    let release = t.join("release");
    let body = wait_for(&release.display().to_string());
    let _earlier = stand_in(
        &s,
        "flock",
        &[
            lock.as_os_str(),
            "bash".as_ref(),
            "-c".as_ref(),
            body.as_ref(),
        ],
    );
    until("the earlier gate holds the lock", &|| {
        !std::process::Command::new("flock")
            .args(["-n".as_ref(), lock.as_os_str(), "true".as_ref()])
            .status()
            .unwrap()
            .success()
    });
    let mut queued = Reap(
        gate_cmd(
            &s,
            &gate,
            &script,
            &["flock".as_ref(), lock.as_os_str()],
            &[],
        )
        .stdout(log_file(&log))
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap(),
    );

    let mut timing = test_timing(&s, &[]);
    until("the timing runs", &|| t.join("on").exists());
    std::fs::write(&release, "").unwrap();
    until("the queued gate builds, or waits for the timing", &|| {
        !cargo_log().is_empty() || log_has("waiting for the CDO timing to end")
    });
    assert_eq!(cargo_log(), "", "the queued gate built beside the timing");
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
    assert_eq!(queued.wait().unwrap().code(), Some(0));
    assert_eq!(cargo_log(), "after\n");
    assert!(log_has("the CDO timing ended"));
}

/// ⟨TLS-135⟩ What the entry check lets through, and its limit:
/// - A gate run by the timing's own command builds at once (perf-bounds' and
///   cdo-speed's builds run under their own timing).
/// - A step of a recorded run (even a quiet one) is checked like any start
///   (review r2, sol: the earlier "a run admits its steps" let a step launched
///   beside a timing build); an inherited `build_entry_admitted` skips nothing.
/// - Any other gate under a timing waits at most CDO_SLOT_ENTRY_WAIT_S, then
///   refuses (exit 1) and builds nothing; check-goldens the same.
///
/// Mutations (2026-11-25), each red, restored, green: `foreign_timing`'s
/// skip of its own line's timing dropped -> the timing's own gate exits 1;
/// `build_entry` returning 0 on the wait's exit 6 -> ci-steps exits 0 and
/// builds; check-goldens' `build_entry` before its run commented out -> it
/// exits 0. (2026-11-26, review r1) its `--regen` guard commented out -> the
/// regen builds (cargo-log `beside`). (review r2) the admission walk put back
/// in `enter_check` (an ancestor with a live record admits) -> the run's step
/// builds beside the timing; `build_entry`'s once-per-process check reading
/// any value (`[ -n ... ]`) -> the step with an inherited value builds.
#[test]
fn cdo_slot_gate_entry_passes_its_own_line_and_refuses_after_its_wait() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    let short = ("CDO_SLOT_ENTRY_WAIT_S", "1");

    let (code, text) = s.run(
        "A",
        &[
            "run",
            "lane",
            "own",
            "--timed",
            "--",
            "bash",
            &gate_script,
            "fmt",
        ],
        &[("PATH", &path), short],
    );
    assert_eq!(code, Some(0), "the timing's own gate did not run: {text}");
    assert!(!text.contains("waiting for the CDO timing"), "{text}");
    assert_eq!(cargo_log(), "after\n");

    let mut timing = test_timing(&s, &[]);
    until("the timing runs", &|| t.join("on").exists());
    // Review r2 (sol): no run admits its steps. The outer shell is a recorded,
    // quiet entry (as `enter` and `build_step` leave it); its step checks for
    // itself and waits (here: refuses after 1 s). And an inherited
    // `build_entry_admitted` (not this process's) skips no check.
    let nested = format!(
        "{RECORD_SELF} bash '{SLOT}' quiet on; \
         build_entry_admitted=1 bash '{gate_script}' fmt; rc=$?; exit $rc"
    );
    let out = {
        let mut c = scrubbed(std::process::Command::new("bash"));
        c.args(["-c", &nested])
            .env("PATH", &path)
            .env("CDO_SLOT_DIR", s.dir());
        for (k, v) in BASE_ENV.iter().chain(&[short]) {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "a run's step: {text}");
    assert_eq!(cargo_log(), "after\n", "a run's step built: {text}");

    let out = gate_cmd(&s, &gate, &script, &[], &[short])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("refused: a CDO timing still runs after 1 s"),
        "{text}"
    );
    assert_eq!(cargo_log(), "after\n", "it built: {text}");
    // check-goldens the same (its stamp skip off: it would build nothing).
    let mut c = gate_cmd(&s, &gate, "check-goldens", &[], &[short]);
    let out = c.env("CHECK_GOLDENS_FORCE", "1").output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("check-goldens: refused: a CDO timing still runs"),
        "{text}"
    );
    assert_eq!(cargo_log(), "after\n", "check-goldens built: {text}");
    // Its regen guard too (review r1, sol): `--regen` builds before the run's.
    let out = gate_cmd(&s, &gate, "check-goldens --regen", &[], &[short])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("check-goldens: refused: a CDO timing still runs"),
        "{text}"
    );
    assert_eq!(
        cargo_log(),
        "after\n",
        "check-goldens --regen built: {text}"
    );
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
}

/// Bash that records its own shell as a build entry, as `cdo-slot enter`
/// writes it (`$CDO_SLOT_DIR/entries/<pid>.<start time>`).
const RECORD_SELF: &str = "mkdir -p \"$CDO_SLOT_DIR/entries\"; \
    st=$(awk '{print $22}' /proc/$$/stat); echo \"$$ $st\" >\"$CDO_SLOT_DIR/entries/$$.$st\";";

/// ⟨TLS-135⟩ The check and a timed acquire cannot miss each other:
/// - A gate that recorded itself and has not yet checked (the ENTER hook holds
///   it there) when a timing begins is a build to that timing: it waits for
///   it, by the record alone (no build name or script matches), and refuses
///   at CDO_SLOT_TIMED_WAIT_S.
/// - A gate parked in its wait (its record taken back) is no build to the
///   timing it parks behind, still draining, though its script name is a build
///   script there: counting it made the two wait on each other.
///
/// Mutations (2026-11-25), each red, restored, green: the entry records left
/// out of `foreign_builds` -> the timing starts beside the paused gate (exit
/// 0); `parked/` left out of its parked loop -> the timing is refused (exit
/// 6); `enter_check` not taking its record back on exit 3 -> the parked
/// gate's record refuses the timing (exit 6). (r8: re-proved on the drained
/// timing, one timing at a time.) (2026-11-26, review r1,
/// Fable) the order: the record written after the decision (the ENTER hook
/// kept just before the write) -> the timing starts beside the paused gate
/// (exit 0).
#[test]
fn cdo_slot_gate_entry_and_a_timing_never_miss_each_other() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let log = t.join("gate.log");
    let log_has = |w: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains(w)
    };

    let mut early = Reap(
        gate_cmd(
            &s,
            &gate,
            &script,
            &[],
            &[("CDO_SLOT_TEST_PAUSE_ENTER_S", "60")],
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap(),
    );
    s.wait_paused();
    let (code, text) = s.run(
        "A",
        &["run", "lane", "timing", "--timed", "--", "true"],
        &[("CDO_SLOT_TIMED_WAIT_S", "2")],
    );
    assert_eq!(code, Some(6), "the timing started beside a gate: {text}");
    assert!(
        text.contains(&format!("PID {} (entry)", early.id())),
        "{text}"
    );
    s.resume();
    assert_eq!(early.wait().unwrap().code(), Some(0));

    // A timing drains (it waits for a stand-in build); a gate that starts then
    // sees the published timing and parks behind it. The drain must not count
    // the parked gate (its script name is a build script here), or the two
    // wait on each other. (One timing at a time, TLS-135 r8: the parked gate is
    // met by the timing it parks behind, not by a second timing.)
    let fake_name = format!("t135p{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let build = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t1 = sleeper();
    let t1pid = t1.id().to_string();
    let mut timing = s.bg(
        "A",
        &["acquire", "lane", "first", "--bind", &t1pid, "--timed"],
        &[
            ("CDO_SLOT_BUILD_NAMES", fake_name.as_str()),
            ("CDO_SLOT_BUILD_SCRIPTS", script.as_str()),
            // HANG, not 20 s: the drain runs while this test starts a second
            // gate and waits for its line, which outlasted 20 s beside a
            // release build (TLS-150). The break (the parked gate counted)
            // still ends in a refusal, after the deadline.
            ("CDO_SLOT_TIMED_WAIT_S", "300"),
        ],
    );
    until("the timing is published", &|| {
        s.run("probe", &["status"], &[]).1.contains("(first)")
    });
    let mut parked = Reap(
        gate_cmd(&s, &gate, &script, &[], &[])
            .stdout(log_file(&log))
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the gate waits", &|| {
        log_has("waiting for the CDO timing to end")
    });
    drop(build);
    assert_eq!(
        timing.0.wait().unwrap().code(),
        Some(4),
        "the parked gate held up the timing"
    );
    drop(t1);
    assert_eq!(parked.wait().unwrap().code(), Some(0));
    assert!(log_has("the CDO timing ended"));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-289⟩ The cycle tests' stand-in build: bash under the name
/// `t289<kind><pid>` (counted through CDO_SLOT_BUILD_NAMES) that runs `body`
/// once `<tmp>/go` exists. Returns (build, its name).
fn cycle_build(s: &Slot, kind: &str, body: &str) -> (Reap, String) {
    let t = s.0.path();
    let name = format!("t289{kind}{}", std::process::id());
    let fake = t.join(&name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let script = format!("{}; {body}", wait_for(&t.join("go").display().to_string()));
    (stand_in(s, &fake, &["-c".as_ref(), script.as_ref()]), name)
}

/// ⟨TLS-289⟩ The timed acquire whose drain counts build `name` (bound to a
/// sleeper, a `poll` s poll, a 60 s drain), its output in `<tmp>/timing.log`,
/// once its timing is published. Returns (sleeper, timing).
fn cycle_timing(s: &Slot, name: &str, poll: &str) -> (Reap, Reap) {
    let t1 = sleeper();
    let t1pid = t1.0.id().to_string();
    let out = log_file(&s.0.path().join("timing.log"));
    let timing = Reap(
        s.cmd(
            "A",
            &["acquire", "lane", "first", "--bind", &t1pid, "--timed"],
            &[
                ("CDO_SLOT_BUILD_NAMES", name),
                ("CDO_SLOT_TIMED_WAIT_S", "60"),
                ("CDO_SLOT_POLL_S", poll),
            ],
        )
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap(),
    );
    until("the timing is published", &|| {
        s.run("probe", &["status"], &[]).1.contains("(first)")
    });
    (t1, timing)
}

/// The PID a cycle fixture's body wrote to `<tmp>/<file>`.
fn pid_in(s: &Slot, file: &str) -> u32 {
    let p = s.0.path().join(file);
    until("the build wrote its child's PID", &|| {
        std::fs::read_to_string(&p).is_ok_and(|t| t.ends_with('\n'))
    });
    std::fs::read_to_string(&p).unwrap().trim().parse().unwrap()
}

/// Whether a ticket of `pid` is in the slot's `sub` folder (`parked`, `queue`).
fn ticket_of(s: &Slot, sub: &str, pid: u32) -> bool {
    std::fs::read_dir(s.dir().join(sub)).is_ok_and(|d| {
        d.flatten().any(|e| {
            std::fs::read_to_string(e.path())
                .is_ok_and(|t| t.split(' ').next() == Some(&pid.to_string()))
        })
    })
}

/// ⟨TLS-289⟩ A build whose descendant waits behind a timing, and that timing's
/// drain, wait on each other: the build cannot end before its descendant is let
/// in, which waits for the timing to end. On 2026-12-10 a timed acquire waited
/// its whole 1800 s for a `ci-steps test` (its `cargo-nextest`) one of whose
/// tests sat in `cdo-slot enter --wait`. The drain now refuses such a timing
/// (exit 6) once it sees the same waiter's ticket on two polls in a row,
/// naming the build and the waiter, and the parked waiter goes on. The build
/// still counts as a build (a `cargo nextest` with one test parked runs
/// others), so the timing never starts beside it.
///
/// Here the stand-in build runs `enter --wait` once the timing is published
/// (only a timing blocks it), then stays. The test sees the waiter blocked
/// (its ticket in `parked/`, its wait line); the refusal naming the exact
/// waiter PID shows the drain saw it on two polls (no "the timing still runs"
/// assert: under load the refusal may come first; review r2, Fable m4).
///
/// Proof (2026-12-10, with Edit): the drain's cycle refusal removed -> red (the
/// timing waited its 60 s and refused as "still running"); restored, green.
#[test]
fn cdo_slot_timed_refuses_a_build_that_waits_for_it() {
    let s = Slot::new();
    let t = s.0.path();
    let body = format!(
        "CDO_SLOT_POLL_S=1 bash '{SLOT}' enter --wait t289 >'{log}' 2>&1 & echo $! >'{t}/waiter'; \
         wait $! && touch '{t}/admitted'; sleep 600; true",
        log = t.join("enter.log").display(),
        t = t.display(),
    );
    let (build, name) = cycle_build(&s, "c", &body);
    let (t1, mut timing) = cycle_timing(&s, &name, "2");
    let bpid = build.0.id();
    std::fs::write(t.join("go"), "").unwrap();
    let wpid = pid_in(&s, "waiter");
    until("the waiter is blocked", &|| {
        ticket_of(&s, "parked", wpid)
            && std::fs::read_to_string(t.join("enter.log"))
                .is_ok_and(|l| l.contains("waiting for the CDO timing to end"))
    });
    let text = || std::fs::read_to_string(t.join("timing.log")).unwrap_or_default();
    let code = timing.0.wait().unwrap().code();
    assert_eq!(code, Some(6), "{}", text());
    assert!(
        text().contains(&format!(
            "build processes and this timing wait on each other: PID {bpid} ({name}), \
             whose descendant PID {wpid} waits in this slot"
        )),
        "{}",
        text()
    );
    until("the waiter is let in once the timing is refused", &|| {
        t.join("admitted").exists()
    });
    drop(build);
    drop(t1);
}

/// ⟨TLS-289 review r1, Fable M2⟩ The same cycle through the queue: the build's
/// child asks `acquire --wait` for the slot the timed acquire holds. The drain
/// refuses the timing, names both, and releases the hold it took itself; the
/// queued waiter then gets the slot.
#[test]
fn cdo_slot_timed_refuses_a_build_whose_child_queues_for_it() {
    let s = Slot::new();
    let t = s.0.path();
    let body = format!(
        "CLAUDE_CODE_SESSION_ID=B CDO_SLOT_POLL_S=1 bash '{SLOT}' acquire queued second --wait \
         >'{t}/acquire.log' 2>&1 & echo $! >'{t}/waiter'; wait $!; echo $? >'{t}/rc'; sleep 600; true",
        t = t.display(),
    );
    let (build, name) = cycle_build(&s, "q", &body);
    let (t1, mut timing) = cycle_timing(&s, &name, "2");
    let bpid = build.0.id();
    std::fs::write(t.join("go"), "").unwrap();
    let wpid = pid_in(&s, "waiter");
    until("the waiter is queued", &|| ticket_of(&s, "queue", wpid));
    let text = || std::fs::read_to_string(t.join("timing.log")).unwrap_or_default();
    let code = timing.0.wait().unwrap().code();
    assert_eq!(code, Some(6), "{}", text());
    assert!(
        text().contains(&format!(
            "build processes and this timing wait on each other: PID {bpid} ({name}), \
             whose descendant PID {wpid} waits in this slot"
        )),
        "{}",
        text()
    );
    until("the queued waiter gets the slot", &|| {
        std::fs::read_to_string(t.join("rc")).is_ok_and(|r| r.trim() == "0")
    });
    assert!(
        s.run("probe", &["status"], &[]).1.contains("(second)"),
        "{}",
        s.run("probe", &["status"], &[]).1
    );
    drop(build);
    drop(t1);
}

/// ⟨TLS-289 review r1, sol⟩ A ticket seen once is no wait: a waiter may be
/// about to get in or leave (under a shared hold, `acquire --wait` with the
/// hold's token returns without waiting). Here a build's child holds a parked
/// ticket (stated by hand: the child's PID and start time, written before the
/// timing starts) for the drain's first poll only; the ticket then goes and the
/// build ends, well inside the drain's 10 s poll. The timing must start, not
/// refuse a cycle.
///
/// Proof (2026-12-10, with Edit): the refusal back on one sighting -> red
/// (exit 6 at the first poll, the cycle named); restored, green.
#[test]
fn cdo_slot_timed_ignores_a_waiter_seen_once() {
    let s = Slot::new();
    let t = s.0.path();
    let body = format!("sleep 600 & echo $! >'{t}/waiter'; wait", t = t.display());
    let (build, name) = cycle_build(&s, "t", &body);
    std::fs::write(t.join("go"), "").unwrap();
    let wpid = pid_in(&s, "waiter");
    let start = live_start_of(wpid).expect("the child runs");
    let parked = s.dir().join("parked");
    std::fs::create_dir_all(&parked).unwrap();
    let ticket = parked.join(format!("{:020}.{wpid}", 1));
    // With its newline: `read` skips a ticket without one (the first try of
    // this test passed for that reason, under the break too).
    std::fs::write(&ticket, format!("{wpid} {start}\n")).unwrap();
    let (t1, mut timing) = cycle_timing(&s, &name, "10");
    let tid = timing.0.id();
    let text = || std::fs::read_to_string(t.join("timing.log")).unwrap_or_default();
    until("the drain's first poll saw the build", &|| {
        text().contains("waiting for build processes to end") || !running(tid)
    });
    std::fs::remove_file(&ticket).unwrap();
    drop(build);
    let code = timing.0.wait().unwrap().code();
    assert_eq!(code, Some(0), "{}", text());
    // ⟨TLS-370⟩ Its timing runs until t1 goes (release would refuse); the hold
    // is bound to t1 too.
    drop(t1);
    assert!(s.wait_free());
}

/// ⟨TLS-289 review r2⟩ A stand-in build with two children (`a`, `b`: sleepers
/// that stand for waiters). Returns (build, its name, a's PID, b's PID).
fn two_waiters(s: &Slot, kind: &str) -> (Reap, String, u32, u32) {
    let t = s.0.path();
    let body = format!(
        "sleep 600 & echo $! >'{t}/a'; sleep 600 & echo $! >'{t}/b'; wait",
        t = t.display()
    );
    let (build, name) = cycle_build(s, kind, &body);
    std::fs::write(t.join("go"), "").unwrap();
    (build, name, pid_in(s, "a"), pid_in(s, "b"))
}

/// Writes ticket number `n` of `pid` in the slot's `parked/`, stated by hand
/// (its PID and start time, with the newline `read` needs). Returns its path.
fn park(s: &Slot, n: u64, pid: u32) -> std::path::PathBuf {
    let parked = s.dir().join("parked");
    std::fs::create_dir_all(&parked).unwrap();
    let ticket = parked.join(format!("{n:020}.{pid}"));
    let start = live_start_of(pid).expect("the child runs");
    std::fs::write(&ticket, format!("{pid} {start}\n")).unwrap();
    ticket
}

/// ⟨TLS-289 review r2, sol blocker, Fable m1⟩ Every waiter of a build counts,
/// not only the last one read: a stable parked waiter `a` beside a churning
/// ticket of the same build (`b`'s, renamed to a newer number every 200 ms, so
/// each 2 s poll reads another) is still seen on two polls in a row, and the
/// timing is refused naming `a`.
///
/// Proof (2026-12-11, with Edit): `foreign_builds` back to one waiter per build
/// (last wins) -> red (no cycle named: the timing waited its 60 s and refused
/// as "still running"); restored, green.
#[test]
fn cdo_slot_timed_sees_a_stable_waiter_beside_a_churning_one() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let s = Slot::new();
    let (build, name, a, b) = two_waiters(&s, "s");
    let bpid = build.0.id();
    park(&s, 1, a);
    let mut churn = park(&s, 2, b);
    let stop = AtomicBool::new(false);
    let (code, text) = std::thread::scope(|sc| {
        sc.spawn(|| {
            for n in 3u64.. {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if stop.load(Relaxed) {
                    break;
                }
                let next = churn.with_file_name(format!("{n:020}.{b}"));
                std::fs::rename(&churn, &next).unwrap();
                churn = next;
            }
        });
        let (t1, mut timing) = cycle_timing(&s, &name, "2");
        let code = timing.0.wait().unwrap().code();
        stop.store(true, Relaxed);
        drop(t1);
        let text = std::fs::read_to_string(s.0.path().join("timing.log")).unwrap_or_default();
        (code, text)
    });
    assert_eq!(code, Some(6), "{text}");
    assert!(
        text.contains(&format!(
            "PID {bpid} ({name}), whose descendant PID {a} waits in this slot"
        )),
        "{text}"
    );
    drop(build);
}

/// ⟨TLS-289 review r2, Fable m2⟩ The two-poll key is the waiter and its
/// ticket, not "a cycle line": waiter `a`'s ticket at one poll and `b`'s at
/// the next (the same build) is no wait, and the timing starts once the build
/// ends. The polls are told apart by the drain itself: the first prints its
/// wait line, the second removes a dead waiter's parked ticket (the test's own
/// PID with start time 1), written with the swap. A 5 s poll leaves the test
/// that long to swap.
///
/// Proof (2026-12-11, with Edit): the key dropped (any cycle line on two polls
/// in a row refuses) -> red (exit 6 at the second poll, `b` named); restored,
/// green.
#[test]
fn cdo_slot_timed_keys_a_cycle_on_its_waiter() {
    let s = Slot::new();
    let t = s.0.path();
    let (build, name, a, b) = two_waiters(&s, "k");
    let first = park(&s, 1, a);
    let (t1, mut timing) = cycle_timing(&s, &name, "5");
    let tid = timing.0.id();
    let text = || std::fs::read_to_string(t.join("timing.log")).unwrap_or_default();
    until("the drain's first poll saw waiter a", &|| {
        text().contains("waiting for build processes to end") || !running(tid)
    });
    let me = std::process::id();
    let dead = s.dir().join("parked").join(format!("{:020}.{me}", 9));
    std::fs::write(&dead, format!("{me} 1\n")).unwrap();
    std::fs::remove_file(&first).unwrap();
    let second = park(&s, 2, b);
    until("the drain's second poll saw waiter b", &|| {
        !dead.exists() || !running(tid)
    });
    std::fs::remove_file(&second).unwrap();
    drop(build);
    let code = timing.0.wait().unwrap().code();
    assert_eq!(code, Some(0), "{}", text());
    // ⟨TLS-370⟩ Its timing runs until t1 goes (release would refuse); the hold
    // is bound to t1 too.
    drop(t1);
    assert!(s.wait_free());
}

/// ⟨TLS-135, the orchestrator's review of the first design⟩ A finished gate
/// that left a child behind (an orphan with the gate's environment and open
/// descriptors) holds no timing up: only the live entry process counts. The
/// first design counted every holder of an inherited `building` descriptor, so
/// such an orphan stalled a timing for CDO_SLOT_TIMED_WAIT_S. And a record whose
/// PID now names another process (its start time differs) is no entry.
///
/// Mutations (2026-11-25), each red, restored, green: the first design's
/// scripts (447eef658's cdo-slot and build-entry) -> the orphan refuses the
/// timing (exit 6); the record's start-time check dropped from
/// `foreign_builds` -> the reused-PID record refuses the timing (exit 6).
/// (2026-11-26, review r1, sol) a dead record's cleanup removing every
/// record of its PID (`entries/<pid>.*`) -> the live record is gone and the
/// timing starts (exit 0).
#[test]
fn cdo_slot_a_finished_gates_orphan_holds_no_timing_up() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let mut leaky = gate_cmd(&s, &gate, &script, &[], &[("TLS135_LEAK", "1")]);
    let gate_run = leaky
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    assert!(Reap(gate_run).wait().unwrap().success());
    let want = format!("CDO_SLOT_DIR={}", s.dir().display());
    // Waited for, not looked at once: the stub's `(sleep 600 &)` child is
    // still `t135-cargo` until its exec, which can come after the gate ends
    // (TLS-150: one look failed under ENG-217's task gate).
    until("precondition: the gate left an orphan", &|| {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok())
            .any(|p| {
                let comm = std::fs::read_to_string(format!("/proc/{p}/comm")).unwrap_or_default();
                let env = std::fs::read(format!("/proc/{p}/environ")).unwrap_or_default();
                comm.trim() == "sleep" && env.split(|b| *b == 0).any(|v| v == want.as_bytes())
            })
    });
    let (code, text) = s.run(
        "A",
        &["run", "lane", "after", "--timed", "--", "true"],
        &[("CDO_SLOT_TIMED_WAIT_S", "2")],
    );
    assert_eq!(
        code,
        Some(0),
        "a finished gate's orphan held up a timing: {text}"
    );

    // A record naming a live process that is not the entry it recorded.
    let other = sleeper();
    let entries = s.dir().join("entries");
    std::fs::create_dir_all(&entries).unwrap();
    let stale = entries.join(format!("{}.1", other.id()));
    std::fs::write(&stale, format!("{} 1\n", other.id())).unwrap();
    let (code, text) = s.run(
        "A",
        &["run", "lane", "reused", "--timed", "--", "true"],
        &[("CDO_SLOT_TIMED_WAIT_S", "2")],
    );
    assert_eq!(
        code,
        Some(0),
        "a reused PID's record held up a timing: {text}"
    );

    // Review r1 (sol): removing the stale record leaves the live record of the
    // same PID (its own generation) in place, and that one still counts.
    std::fs::write(&stale, format!("{} 1\n", other.id())).unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", other.id())).unwrap();
    let start = stat
        .rsplit_once(") ")
        .unwrap()
        .1
        .split(' ')
        .nth(19)
        .unwrap()
        .to_string();
    let live = entries.join(format!("{}.{start}", other.id()));
    std::fs::write(&live, format!("{} {start}\n", other.id())).unwrap();
    let (code, text) = s.run(
        "A",
        &["run", "lane", "live", "--timed", "--", "true"],
        &[("CDO_SLOT_TIMED_WAIT_S", "1")],
    );
    assert_eq!(code, Some(6), "the live record did not count: {text}");
    assert!(
        text.contains(&format!("PID {} (entry)", other.id())),
        "{text}"
    );
    assert!(!stale.exists(), "the stale record stayed");
    assert!(
        live.exists(),
        "the stale record's cleanup took the live one"
    );
}

/// ⟨TLS-135 review r1, sol and Fable⟩ TLS-108's deadlock by the record: a
/// lane's real `ci-steps perf-bounds` (a stand-in test binary, no build) is
/// admitted while a landing holds the slot, records itself, and queues for the
/// slot. The landing's timed acquire must not wait for it (the gate waits for
/// the landing's slot): the step is quiet while it waits (`build_step` around
/// its acquire). The same for a run that runs `perf-bounds` as a step (`ci-steps
/// all`; review r2, Fable): quiet while its step runs. And quiet is a state an
/// entry enters, never one read from the process tree (review r2, sol): an
/// entry whose waiter runs in the background is free to run on and stays a
/// build.
///
/// Mutations (2026-11-26), each red, restored, green: `build_step` around
/// perf-bounds' acquire replaced by a plain call -> the landing's timing is
/// refused, exit 6; `build_step` running its step without `quiet on` -> the
/// first timing is refused, exit 6 (that one break covers both the step's
/// acquire and the nested run's step: they share `build_step`, so the nested
/// part has no break of its own); `foreign_builds` skipping every
/// entry that is an ancestor of a waiter (r1's rule without its quiescence
/// test) -> the background waiter's entry is not counted (exit 4).
#[test]
fn cdo_slot_a_queued_entry_does_not_hold_up_the_timing_it_waits_for() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/perf_bounds.rs"))
        .unwrap();
    let declared = src
        .split_once("\nmod release_checks")
        .unwrap()
        .1
        .lines()
        .filter(|l| l.trim() == "#[test]")
        .count();
    let bin = t.join("perf-bounds-stand-in");
    std::fs::write(
        &bin,
        format!(
            "#!/usr/bin/env bash\n\
             if [ \"$1\" = --list ]; then\n\
             case \" $* \" in *\" --ignored \"*) exit 0 ;; esac\n\
             for ((i = 0; i < {declared}; i++)); do echo \"release_checks::t$i: test\"; done; exit 0\n\
             fi\nexit 0\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let token = ("CDO_SLOT_TOKEN", "tls135-land");
    let holder = sleeper();
    let hpid = holder.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "landing", "--bind", &hpid],
        &[token],
    );
    assert_eq!(code, Some(0), "{text}");

    let queue = s.dir().join("queue");
    let queued = || {
        std::fs::read_dir(&queue)
            .map(|d| d.flatten().count())
            .unwrap_or(0)
    };
    let bin_s = bin.display().to_string();
    // Ended with the slot folder's processes when the test ends.
    let _lane = Reap(
        gate_cmd(
            &s,
            &gate,
            &format!("{script} perf-bounds"),
            &[],
            &[
                ("CI_STEPS_PERF_BOUNDS_BIN", bin_s.as_str()),
                NO_HOST_PRESSURE,
            ],
        )
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap(),
    );
    until("the lane's perf-bounds queues for the slot", &|| {
        queued() == 1
    });
    let t1 = sleeper();
    let t1pid = t1.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "timing", "--bind", &t1pid, "--timed"],
        &[
            token,
            ("CDO_SLOT_BUILD_SCRIPTS", script.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "3"),
        ],
    );
    assert_eq!(
        code,
        Some(4),
        "the queued gate held up the landing's timing: {text}"
    );
    drop(t1);
    until("the landing's timing ended", &|| {
        s.probe().ends_with("timed=0")
    });

    // The nested path (review r2, Fable): a run that runs `perf-bounds` as a
    // step (`ci-steps all`), through the real build_entry and build_step.
    let entry_lib = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry");
    let gate_script = gate.join(&script).display().to_string();
    let parent = format!(
        "source '{entry_lib}'; build_entry all || exit 9; \
         build_step bash '{gate_script}' perf-bounds; exit $?"
    );
    let probe_env = gate_cmd(
        &s,
        &gate,
        &script,
        &[],
        &[
            ("CI_STEPS_PERF_BOUNDS_BIN", bin_s.as_str()),
            NO_HOST_PRESSURE,
        ],
    );
    let mut nested = scrubbed(std::process::Command::new("bash"));
    nested
        .args(["-c", &parent])
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    for (k, v) in probe_env.get_envs() {
        if let Some(v) = v {
            nested.env(k, v);
        }
    }
    let _nested = Reap(
        nested
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the nested perf-bounds queues", &|| queued() == 2);
    let tn = sleeper();
    let tnpid = tn.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "timing-n", "--bind", &tnpid, "--timed"],
        &[
            token,
            ("CDO_SLOT_BUILD_SCRIPTS", script.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "3"),
        ],
    );
    assert_eq!(
        code,
        Some(4),
        "the nested run's queued step held up the landing's timing: {text}"
    );
    drop(tn);
    until("the landing's timing ended", &|| {
        s.probe().ends_with("timed=0")
    });

    // Review r2 (sol): an entry whose waiter runs in the background is free to
    // run on; it did not say quiet, so it stays a build.
    let slot = SLOT;
    let body = format!(
        "{RECORD_SELF} bash '{slot}' acquire lane queued --wait --bind $$ & sleep 600; wait"
    );
    let _branchy = stand_in(&s, "bash", &["-c".as_ref(), body.as_ref()]);
    until("the third entry queues", &|| queued() == 3);
    let t2 = sleeper();
    let t2pid = t2.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "timing2", "--bind", &t2pid, "--timed"],
        &[token, ("CDO_SLOT_TIMED_WAIT_S", "2")],
    );
    assert_eq!(
        code,
        Some(6),
        "an entry with a step beside its waiter was not counted: {text}"
    );
    assert!(text.contains("(entry)"), "{text}");
    drop(t2);
}

/// ⟨TLS-135 review r1, sol⟩ An ancestor that a running timing does not count
/// (it is that timing's own ancestor) admits no new step: a gate its recorded
/// entry launches beside the timing, after the timer's scan, must check like
/// a new run, and waits (here: refuses after its 1 s). Review r2 (sol): the
/// same for a quiet entry a timing skipped: a step it launches after the
/// timing began checks for itself.
///
/// Mutations (2026-11-26), each red, restored, green: (r1) the walk in
/// `enter_check` no longer stopping at a timing's own line -> the gate is
/// admitted and builds beside the timing. (r2, no run admits its steps any
/// more) an admission walk put back in `enter_check` (an ancestor with a live
/// record admits) -> the first gate builds beside its timing (the second part
/// is not reached; the same break, so no separate proof).
#[test]
fn cdo_slot_a_timers_own_ancestor_admits_no_step_beside_it() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let gate_script = gate.join(&script).display().to_string();
    let td = t.display().to_string();
    let body = format!(
        "{RECORD_SELF} \
         bash '{SLOT}' run lane timing --timed -- bash -c 'touch {td}/on; {w_end}; touch {td}/off' & \
         {w_on}; \
         bash '{gate_script}' fmt; echo $? >{td}/gate-rc; touch {td}/end; wait",
        w_end = wait_for(&format!("{td}/end")),
        w_on = wait_for(&format!("{td}/on"))
    );
    let out = gate_cmd(&s, &gate, &script, &[], &[("CDO_SLOT_ENTRY_WAIT_S", "1")]);
    let mut c = scrubbed(std::process::Command::new("bash"));
    c.args(["-c", &body]);
    for (k, v) in out.get_envs() {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    let out = c.output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let rc = std::fs::read_to_string(t.join("gate-rc")).unwrap_or_default();
    assert_eq!(rc.trim(), "1", "the gate beside the timing: {text}");
    assert_eq!(cargo_log(), "", "it built beside the timing: {text}");
    for f in ["on", "off", "end"] {
        let _ = std::fs::remove_file(t.join(f));
    }

    // A quiet entry the timing skipped launches a gate after the timing began.
    let body = format!(
        "{RECORD_SELF} bash '{SLOT}' quiet on || exit 9; touch {td}/quiet; \
         {w_on}; \
         bash '{gate_script}' fmt; echo $? >{td}/gate-rc2",
        w_on = wait_for(&format!("{td}/on"))
    );
    let env = gate_cmd(&s, &gate, &script, &[], &[("CDO_SLOT_ENTRY_WAIT_S", "1")]);
    let mut c = scrubbed(std::process::Command::new("bash"));
    c.args(["-c", &body]);
    for (k, v) in env.get_envs() {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    let mut quiet = Reap(
        c.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the entry is quiet", &|| t.join("quiet").exists());
    let mut timing = test_timing(&s, &[]);
    until("the timing runs beside the quiet entry", &|| {
        t.join("on").exists()
    });
    assert!(quiet.wait().unwrap().success());
    let rc = std::fs::read_to_string(t.join("gate-rc2")).unwrap_or_default();
    assert_eq!(rc.trim(), "1", "the quiet entry's new step");
    assert_eq!(cargo_log(), "", "the quiet entry's new step built");
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
}

/// ⟨TLS-135 review r1, sol⟩ The wait is one deadline per gate: when one timing
/// ends and another begins before the gate's next decision, the gate's second
/// round counts from the first round's start, not from zero. And no sleep
/// passes the deadline (a 15 s poll does not stretch a 1 s wait).
///
/// Mutations (2026-11-26), each red, restored, green: `awake_start` moved into
/// `enter_wait`'s round loop -> the gate waits its whole 8 s again after the
/// second timing begins; the nap no longer capped to the time left -> the 1 s
/// wait takes its 15 s poll. (TLS-150 widened both to 60 s and 120 s, with
/// bounds derived from them; proofs in TLS-150's CHANGELOG entry.)
///
/// ⟨TLS-164⟩ The gate's awake clock is declared (`CDO_AWAKE_TEST_CLOCK_FILE`),
/// moved only by this test: each nap says the time left, read exactly, and no
/// host load spends any of a deadline. On the real clock both parts failed
/// landings under load: a first check that took the whole 10 s (no nap), and
/// the second part's 40 s for A's end, the decision and B's start.
/// Mutations (2026-12-01), each red, restored, green: `awake_start` moved into
/// the round loop -> round two's nap says 60 s; the nap not capped -> it says
/// 120 s. Load (a `sleep 11` after `enter_wait`'s `awake_start`): the old test
/// failed "the wait never napped" (the landing failure), this one passes.
///
/// ⟨TLS-186⟩ Each nap is read from the clock's naps log: the argument
/// `awake_nap` was given, which a real gate sleeps. Before, the test read an
/// echo written beside it, and a break of the `awake_nap` line alone stayed
/// green. Mutation (2026-12-03, TLS-186; the card's proof): only enter_wait's
/// `awake_nap "$nap_us"` made `awake_nap $((poll * 1000000))` -> the first nap
/// reads 120000000 (red); restored, green.
#[test]
fn cdo_slot_gate_entry_waits_one_deadline_in_all() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let log = t.join("gate.log");
    let text = || std::fs::read_to_string(&log).unwrap_or_default();
    let clock = t.join("awake-us");
    let clock_env = clock.display().to_string();
    let set_clock = |secs| set_awake_clock(&clock, secs);
    // ⟨TLS-186⟩ The first nap enter_wait gave `awake_nap` from byte `from` of
    // the clock's naps log on (the argument itself, not an echo of it).
    let nap_after = |from: usize| nap_of(&clock, "cdo-slot:enter_wait", from);
    let spawn_gate = |env: &[(&str, &str)]| {
        Reap(
            gate_cmd(&s, &gate, &script, &[], env)
                .stdout(log_file(&log))
                .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
                .spawn()
                .unwrap(),
        )
    };

    // No sleep past the deadline: with 10 s left of its 10 s, the nap is
    // 10 s, not the 120 s poll.
    set_clock(0);
    let mut timing = test_timing(&s, &[]);
    until("the timing runs", &|| t.join("on").exists());
    let mut g = spawn_gate(&[
        ("CDO_SLOT_ENTRY_WAIT_S", "10"),
        ("CDO_SLOT_POLL_S", "120"),
        ("CDO_AWAKE_TEST_CLOCK_FILE", &clock_env),
    ]);
    until("the wait naps", &|| nap_after(0).is_some());
    assert_eq!(
        nap_after(0),
        Some(10_000_000),
        "the nap was not capped to the time left: {}",
        text()
    );
    set_clock(10);
    let gid = g.id();
    until("the gate ends at its deadline", &|| !running(gid));
    assert_eq!(g.wait().unwrap().code(), Some(1), "{}", text());
    assert!(
        text().contains("refused: a CDO timing still runs after 10 s"),
        "{}",
        text()
    );
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
    for f in ["on", "off", "end"] {
        std::fs::remove_file(t.join(f)).unwrap();
    }

    // One deadline of 60 s, 20 s of it spent in round one: round two's first
    // nap has 40 s left (the break, a deadline per round, says 60 s).
    set_clock(0);
    // Timing A, the gate waits; A ends, and at the gate's next decision (the
    // ENTER hook holds it there) timing B begins. The hook's 600 s is only how
    // long it holds: the declared clock does not move meanwhile.
    let mut a = test_timing(&s, &[]);
    until("timing A runs", &|| t.join("on").exists());
    let mut g = spawn_gate(&[
        ("CDO_SLOT_ENTRY_WAIT_S", "60"),
        ("CDO_SLOT_POLL_S", "120"),
        ("CDO_SLOT_TEST_PAUSE_ENTER_S", "600"),
        ("CDO_AWAKE_TEST_CLOCK_FILE", &clock_env),
    ]);
    s.wait_paused();
    s.resume();
    until("the gate waits", &|| {
        text().contains("waiting for the CDO timing to end")
    });
    set_clock(20);
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(a.wait().unwrap().code(), Some(0));
    let gid = g.id();
    until("the gate's next decision is held", &|| {
        let stat = std::fs::read_to_string(format!("/proc/{gid}/stat")).unwrap_or_default();
        if stat
            .rsplit_once(") ")
            .is_none_or(|(_, r)| r.starts_with('Z'))
        {
            panic!(
                "the gate ended before its next decision: {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
        }
        std::fs::read_dir(s.dir())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("paused."))
    });
    s.wait_paused();
    // B's timing lock is taken at once; its build wait then sees the gate's
    // record until the gate parks again.
    let _b = s.bg(
        "A",
        &["run", "lane", "b", "--timed", "--", "sleep", "600"],
        &[],
    );
    until("timing B begins", &|| {
        s.run("probe", &["status"], &[])
            .1
            .contains("timed by lane since")
    });
    let mark = naps_end(&clock);
    s.resume();
    until("round two naps", &|| nap_after(mark).is_some());
    let nap = nap_after(mark);
    assert_eq!(
        nap,
        Some(40_000_000),
        "round two did not count from round one's start: {nap:?}\n{}",
        text()
    );
    set_clock(60);
    until("the gate ends at its deadline", &|| !running(gid));
    assert_eq!(g.wait().unwrap().code(), Some(1), "the gate under timing B");
    // It reached round two: it parked behind B and refused there, in its wait
    // (which names the timing), not at the first round's deadline check right
    // after the decision ("CDO timings still ran") (sol, TLS-150 r1).
    let text = text();
    assert!(
        text.contains("refused: a CDO timing still runs after 60 s") && text.contains("(b)"),
        "the gate did not park behind timing B: {text}"
    );
}

const AWAKE_CLOCK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/awake-clock");

/// `bash <script>` (a file in `dir` that sources scripts/awake-clock) with
/// `env`; (exit, stdout, stderr).
fn awake_script(
    dir: &std::path::Path,
    body: &str,
    env: &[(&str, &str)],
) -> (Option<i32>, String, String) {
    let script = dir.join("t186.sh");
    std::fs::write(&script, format!("set -e\nsource '{AWAKE_CLOCK}'\n{body}\n")).unwrap();
    let mut cmd = crate::clean_env::command("bash");
    cmd.arg(&script);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// ⟨TLS-186⟩ Under the test clock, `awake_nap` logs what it was given, one
/// line `<script>:<function> <us>` per nap, so a test sees every call site's
/// argument (before, the hook dropped it). Two functions and the script's top
/// level (`main`, as land's mem-wait loop) are told apart by name.
///
/// Mutation (2026-12-03, TLS-186): the log line writes a constant (`... 0`)
/// instead of `$1` -> the values differ (red); restored, green.
#[test]
fn awake_nap_logs_its_caller_and_argument_under_the_test_clock() {
    let dir = tempfile::tempdir().unwrap();
    let clock = dir.path().join("awake-us");
    set_awake_clock(&clock, 0);
    let (code, out, err) = awake_script(
        dir.path(),
        "first() { awake_nap 1234; }\nsecond() { awake_nap 5678; }\nfirst\nsecond\nawake_nap 42",
        &[("CDO_AWAKE_TEST_CLOCK_FILE", clock.to_str().unwrap())],
    );
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(
        std::fs::read_to_string(naps_file(&clock)).unwrap(),
        "t186.sh:first 1234\nt186.sh:second 5678\nt186.sh:main 42\n"
    );
    assert_eq!(nap_of(&clock, "t186.sh:second", 0), Some(5678));
    let from = "t186.sh:first 1234\n".len();
    assert_eq!(
        nap_of(&clock, "t186.sh:first", from),
        None,
        "after the offset"
    );
}

/// ⟨TLS-186⟩ A test clock file that cannot be read is a test bug: the script
/// says so on stderr and stops with exit 5 (before, under `set -e`, it ended
/// with exit 1 and no word).
///
/// Mutation (2026-12-03, TLS-186): `awake_read`'s old assignment restored
/// (`clocks="0 0 $(cat ... 2>/dev/null)"` with no `|| { ...; exit 5; }`) ->
/// exit 1, no message (red); restored, green. The empty-file check dropped
/// -> the empty file's case runs on (red); restored, green.
#[test]
fn awake_clock_refuses_a_missing_test_clock_file() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-clock");
    let (code, out, err) = awake_script(
        dir.path(),
        "awake_start\necho unreachable",
        &[("CDO_AWAKE_TEST_CLOCK_FILE", missing.to_str().unwrap())],
    );
    assert_eq!(code, Some(5), "{out}{err}");
    assert!(
        err.contains(&format!(
            "awake-clock: CDO_AWAKE_TEST_CLOCK_FILE names no readable file: {}",
            missing.display()
        )),
        "{err}"
    );
    assert!(!out.contains("unreachable"), "{out}");

    // Review r1 (Fable): an empty clock file is no clock either.
    let empty = dir.path().join("empty-clock");
    std::fs::write(&empty, "").unwrap();
    let (code, out, err) = awake_script(
        dir.path(),
        "awake_start\necho unreachable",
        &[("CDO_AWAKE_TEST_CLOCK_FILE", empty.to_str().unwrap())],
    );
    assert_eq!(code, Some(5), "{out}{err}");
    assert!(
        err.contains(&format!(
            "awake-clock: CDO_AWAKE_TEST_CLOCK_FILE holds no microsecond count: {}",
            empty.display()
        )),
        "{err}"
    );
    assert!(!out.contains("unreachable"), "{out}");
}

/// ⟨TLS-186⟩ The real nap (no test clock): the hook never runs `awake_nap`'s
/// own `sleep` line, so its text (microseconds to `sleep`'s seconds) is pinned
/// here, on a real sleep, through bash's trace: a tiny argument keeps its
/// leading zeros, a larger one its whole seconds.
///
/// Mutations (2026-12-03, TLS-186): `printf '%06d'` made `printf '%d'` -> `sleep
/// 0.50000` for 50000 us (red); the whole seconds dropped (`sleep "0.$(...)"`)
/// -> `sleep 0.200000` for 1200000 us (red). Each restored, green.
#[test]
fn awake_nap_sleeps_its_argument_on_the_real_clock() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, err) = awake_script(
        dir.path(),
        "PS4='+ '\nset -x\nawake_nap 50000\nawake_nap 1200000\nset +x",
        &[],
    );
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(err.contains("+ sleep 0.050000\n"), "{err}");
    assert!(err.contains("+ sleep 1.200000\n"), "{err}");
}

/// ⟨TLS-186, D5⟩ `acquire --wait --timeout` never sleeps a whole poll past its
/// timeout: its nap is capped to the awake time left (before, a plain `sleep
/// "$poll"`: `--timeout 2` with a 15 s poll refused at about 15 s). On the
/// declared test clock (no real-time bound a loaded host could break; Fable
/// r1): the slot is held, so the acquire never reaches the `free` branch and
/// sets no publish deadline, and its waits nap through `awake_nap` only.
/// With the clock at 0 its nap is the 2 s left, not the 15 s poll; at 2 s it
/// refuses.
///
/// Mutation (2026-12-03, TLS-186): the loop's `awake_nap "$nap_us"` back to
/// `sleep "$poll"` -> no nap is logged ("never: the acquire naps", red);
/// restored, green.
#[test]
fn cdo_slot_acquire_timeout_never_sleeps_past_its_deadline() {
    let s = Slot::new();
    let (code, text) = s.run("A", &["acquire", "t186", "held"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let clock = s.0.path().join("awake-us");
    set_awake_clock(&clock, 0);
    let clock_env = clock.display().to_string();
    let log = s.0.path().join("late.log");
    let text = || std::fs::read_to_string(&log).unwrap_or_default();
    let mut late = Reap(
        s.cmd(
            "B",
            &["acquire", "t186", "late", "--wait", "--timeout", "2"],
            &[
                ("CDO_SLOT_POLL_S", "15"),
                ("CDO_AWAKE_TEST_CLOCK_FILE", &clock_env),
            ],
        )
        .stdout(log_file(&log))
        .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .spawn()
        .unwrap(),
    );
    until("the acquire naps", &|| {
        nap_of(&clock, "cdo-slot:acquire", 0).is_some()
    });
    assert_eq!(
        nap_of(&clock, "cdo-slot:acquire", 0),
        Some(2_000_000),
        "the nap was not capped to the time left: {}",
        text()
    );
    set_awake_clock(&clock, 2);
    let lid = late.id();
    until("the acquire ends at its timeout", &|| !running(lid));
    assert_eq!(late.wait().unwrap().code(), Some(1), "{}", text());
    assert!(text().contains("not taken after 2 s"), "{}", text());
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r1, sol⟩ What the entry check cannot check, it refuses:
/// - A record that cannot be made (here `entries` is a file) is no admission
///   on a host that can hold the slot: exit 1, nothing built.
/// - A timing whose file names an ancestor of the gate, but with another start
///   time (the PID now names another process), is not the gate's own: the
///   gate waits, here refusing after 1 s.
///
/// Mutations (2026-11-26), each red, restored, green: `enter_check` returning 0
/// where its record cannot be made -> the gate builds; `build_entry` going on
/// after an `enter` error -> the gate builds; `foreign_timing`'s start-time
/// comparison dropped -> the gate takes the timing as its own and builds.
/// (Since TLS-135 r13 the record carries `kept=1` and, as an older cdo-slot
/// writes it, no lock key: `scan_once` takes the key from the holder's
/// fdinfo (`locks_key`) and reaches the binding rule's start-time check.
/// Mutation (2026-11-27, after the rebase): `locks_key` failing -> the gate
/// refuses at once ("cannot tell") instead of waiting (red); restored, green.)
#[test]
fn cdo_slot_gate_entry_refuses_what_it_cannot_check() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    std::fs::create_dir_all(s.dir()).unwrap();
    std::fs::write(s.dir().join("entries"), "").unwrap();
    let out = gate_cmd(&s, &gate, &script, &[], &[]).output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("cannot record this run"), "{text}");
    assert_eq!(cargo_log(), "", "it built without a record: {text}");
    std::fs::remove_file(s.dir().join("entries")).unwrap();

    // A timing of a reused PID: its locks held by stand-ins, its file naming
    // the gate's parent shell with start time 1.
    let d = s.dir().display().to_string();
    let gate_script = gate.join(&script).display().to_string();
    let body = format!(
        "mkdir -p {d}/id {d}/timings; \
         flock -s {d}/timed.lock sleep 600 & l1=$!; flock -x {d}/id/timed.feedfeedfeedfeed sleep 600 & l2=$!; \
         timeout 30 bash -c 'until ! flock -n -x {d}/timed.lock true && ! flock -n -s {d}/id/timed.feedfeedfeedfeed true; do sleep 0.05; done' || exit 9; \
         printf 'owner=old\\nreason=r\\nsince=2026-11-26T00:00:00Z\\npid=%s\\npid_start=1\\ntaker_start=%s\\nkept=1\\n' $$ \"$(awk '{{print $22}}' /proc/$l2/stat)\" >{d}/timings/feedfeedfeedfeed; \
         bash '{gate_script}' fmt; rc=$?; pkill -P $l1; pkill -P $l2; kill $l1 $l2; exit $rc"
    );
    // ⟨TLS-415⟩ An ancestor of our user that cannot be read, older than the
    // taker (here this process, by the test hook; on a host reached over ssh,
    // its `sshd: <user>@notty`), holds nothing: the record says when its taker
    // started, as a real one does.
    let me = std::process::id().to_string();
    let env = gate_cmd(
        &s,
        &gate,
        &script,
        &[],
        &[
            ("CDO_SLOT_ENTRY_WAIT_S", "1"),
            ("CDO_SLOT_TEST_UNREADABLE_PID", me.as_str()),
        ],
    );
    let mut c = scrubbed(std::process::Command::new("bash"));
    c.args(["-c", &body]);
    for (k, v) in env.get_envs() {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    let out = c.output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("refused: a CDO timing still runs"), "{text}");
    assert_eq!(
        cargo_log(),
        "",
        "it took a reused PID's timing as its own: {text}"
    );
}

/// The env of a `gate_cmd` (BASE_ENV, the stub PATH, the slot) plus `env`, on
/// `bash -c <body>`.
fn gate_shell(
    s: &Slot,
    gate: &std::path::Path,
    script: &str,
    body: &str,
    env: &[(&str, &str)],
) -> std::process::Command {
    let base = gate_cmd(s, gate, script, &[], env);
    let mut c = scrubbed(std::process::Command::new("bash"));
    c.args(["-c", body]);
    for (k, v) in base.get_envs() {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    c
}

/// ⟨TLS-135 review r2, sol⟩ The production run: a real `ci-steps task` (its
/// steps stubbed) is in its `fmt` step when a foreign timing begins. The
/// timing waits for the step (its record), not for the run, which is quiet
/// while its step runs; after the step the run is admitted afresh and waits
/// for the timing (review r3): it pauses between its steps, builds nothing
/// beside the timing, and ends green.
///
/// Mutation (2026-11-26): `build_step` running its step without `quiet on` ->
/// the timing waits for the run while the run's next step waits for the timing:
/// the timing is refused (red); restored, green.
#[test]
fn cdo_slot_a_run_pauses_between_its_steps_for_a_timing() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let repo = t.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    crate::git::run(&repo, &["init", "-q"]);
    let grammar = t.join("grammar");
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    let go = t.join("go").display().to_string();
    let gs = grammar.display().to_string();
    let log = t.join("task.log");
    let mut task = Reap(
        gate_cmd(
            &s,
            &gate,
            &format!("{script} task"),
            &[],
            &[
                ("TLS135_HOLD", go.as_str()),
                ("TREE_SITTER_AL_PATH", gs.as_str()),
            ],
        )
        .current_dir(&repo)
        .stdout(log_file(&log))
        .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .spawn()
        .unwrap(),
    );
    until("the run's fmt step builds", &|| {
        t.join("fmt-running").exists()
    });
    // HANG, not 15 s: the drain must outlast this test's next steps under a
    // gate's load (TLS-150); a timing that never begins fails `until` below.
    let mut timing = test_timing(&s, &[("CDO_SLOT_TIMED_WAIT_S", "300")]);
    until("the timing waits for the step", &|| {
        s.run("probe", &["status"], &[])
            .1
            .contains("timed by lane since")
    });
    std::fs::write(&go, "").unwrap();
    let tid = timing.id();
    until("the timing begins between the run's steps", &|| {
        let st = std::fs::read_to_string(format!("/proc/{tid}/stat")).unwrap_or_default();
        if st.rsplit_once(") ").is_none_or(|(_, r)| r.starts_with('Z')) {
            panic!(
                "the timing ended without beginning: {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
        }
        t.join("on").exists()
    });
    assert_eq!(cargo_log(), "after\n", "a step built beside the timing");
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
    let code = task.wait().unwrap().code();
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(code, Some(0), "{text}");
    // No step built while the timing ran (each would log `beside`): the run
    // paused between its steps.
    assert!(!cargo_log().contains("beside"), "{}", cargo_log());
}

/// ⟨TLS-135 review r2, sol and Fable⟩ A timing that scans while a gate writes
/// its record (CDO_SLOT_TEST_WRITE_PAUSE_S with WRITE_RESUME holds the write
/// half done until the test resumes it, once the timing runs) neither
/// removes the record's temporary file (only exact `<pid>.<start>` names are
/// judged) nor lets the gate build beside it: the record is complete before
/// the decision, whatever the order of the lines around the ENTER hook.
///
/// Mutations (2026-11-26), each red, restored, green: the scan judging every
/// name in `entries/` again -> the temporary file is removed, the gate cannot
/// write its record and refuses (exit 1); the decision moved before the record
/// write, the ENTER hook left after both (Fable's mutant) -> the gate builds
/// beside the timing. Re-proved with the handshake (2026-11-27, after the
/// TLS-135 landing failed): the first -> the gate refuses once its record's
/// rename fails and never writes its second record ("never: a pause hook was
/// reached", red); the second -> cargo-log `beside` (red); each restored,
/// green. Under heavy load the old fixed 4 s pause failed 7/7 (the timing
/// took 14-23 s to begin, after the gate had rightly found none and built);
/// this version passed 55/55 under the same load.
#[test]
fn cdo_slot_a_timing_scan_during_a_record_write_neither_breaks_nor_misses_it() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let log = t.join("gate.log");
    let mut g = Reap(
        gate_cmd(
            &s,
            &gate,
            &script,
            &[],
            &[
                ("CDO_SLOT_TEST_WRITE_PAUSE_S", "60"),
                // Only the entry record's writes pause.
                ("CDO_SLOT_TEST_WRITE_RESUME", "/entries/"),
            ],
        )
        .stdout(log_file(&log))
        .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .spawn()
        .unwrap(),
    );
    // The gate's record is half written (its temporary file only) until the
    // timing has drained, committed and runs its command (`on`): a handshake,
    // not a race against a fixed pause (the 2026-11-27 landing: under load the
    // timing began after a 4 s pause had ended, so the gate rightly found no
    // timing and built first).
    s.wait_paused();
    let mut timing = test_timing(&s, &[]);
    until("the timing runs", &|| t.join("on").exists());
    s.resume();
    until("the gate decided", &|| {
        let l = std::fs::read_to_string(&log).unwrap_or_default();
        l.contains("waiting for the CDO timing")
            || l.contains("refusing")
            || !cargo_log().is_empty()
    });
    assert_eq!(cargo_log(), "", "the gate built beside the timing");
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
    // Its record again, after the wait: paused like the first.
    s.wait_paused();
    s.resume();
    let code = g.wait().unwrap().code();
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(cargo_log(), "after\n", "{text}");
}

/// ⟨TLS-135 review r2, sol⟩ The deadline holds when timings hand over between
/// the wait's probe and its decision, round after round: each decision finds a
/// new timing (it began at the ENTER hook), and each ends before the next
/// probe (at the RETRY hook). The gate refuses at its 3 s, not never.
///
/// Mutation (2026-11-26): the deadline check after a decision that found a
/// timing dropped -> the gate never refuses over 12 handovers (red); restored,
/// green.
///
/// ⟨TLS-186⟩ On the declared awake clock (the gate only, never BASE_ENV): on
/// real time a loaded host could spend the 3 s before the gate first parked,
/// and the test then failed at "the gate waits" (load changed the outcome).
/// The clock stays at 0 until round 2's decision, then reads 3 s: the gate
/// refuses at the check after that decision. Mutation (2026-12-03, re-run on
/// the converted test): the same break -> "the gate never refused over 12
/// handovers" (red); restored, green.
#[test]
fn cdo_slot_gate_entry_deadline_holds_over_repeated_handovers() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let clock = t.join("awake-us");
    set_awake_clock(&clock, 0);
    let clock_env = clock.display().to_string();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    // The first decision finds timing 0, which then ends; then, each round:
    // ENTER (start timing i), RETRY (end it).
    let start_timing = |i: usize| {
        let tn = t.display().to_string();
        let body = wait_for(&format!("{tn}/end{i}"));
        let r = s.bg(
            "A",
            &[
                "run",
                "lane",
                &format!("t{i}"),
                "--timed",
                "--",
                "bash",
                "-c",
                &body,
            ],
            &[],
        );
        // Its TIMING line: the hold's line names the reason too, and it is
        // there before the timing is published.
        until("the timing has begun", &|| {
            s.run("probe", &["status"], &[])
                .1
                .lines()
                .any(|l| l.starts_with("timed by") && l.contains(&format!("(t{i})")))
        });
        r
    };
    let mut timings = vec![start_timing(0)];
    let mut g = Reap(
        gate_cmd(
            &s,
            &gate,
            &script,
            &[],
            &[
                ("CDO_SLOT_ENTRY_WAIT_S", "3"),
                ("CDO_SLOT_TEST_PAUSE_ENTER_S", "60"),
                ("CDO_SLOT_TEST_PAUSE_RETRY_S", "60"),
                ("CDO_AWAKE_TEST_CLOCK_FILE", &clock_env),
            ],
        )
        .stdout(log_file(&t.join("gate.log")))
        .stderr(
            std::fs::OpenOptions::new()
                .append(true)
                .open(t.join("gate.log"))
                .unwrap(),
        )
        .spawn()
        .unwrap(),
    );
    let gate_log = || std::fs::read_to_string(t.join("gate.log")).unwrap_or_default();
    // The first `enter`'s decision: timing 0 runs.
    s.wait_paused();
    s.resume();
    let gid = g.id();
    let gate_alive = || {
        std::fs::read_to_string(format!("/proc/{gid}/stat"))
            .ok()
            .and_then(|st| st.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
            .unwrap_or(false)
    };
    let paused_or_done = || {
        !gate_alive()
            || std::fs::read_dir(s.dir())
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("paused."))
    };
    // Once the gate waits (parked), timing 0 ends: the wait's probe sees none,
    // and the gate decides again.
    until("the gate waits", &|| {
        std::fs::read_dir(s.dir().join("parked"))
            .map(|d| d.flatten().count() > 0)
            .unwrap_or(false)
    });
    std::fs::write(t.join("end0"), "").unwrap();
    assert_eq!(timings[0].wait().unwrap().code(), Some(0));
    let mut ended = false;
    for i in 1..=12 {
        // ENTER: the next decision; timing i begins first.
        until("the gate's next window", &paused_or_done);
        if !gate_alive() {
            ended = true;
            break;
        }
        s.wait_paused();
        timings.push(start_timing(i));
        if i == 2 {
            // Round 2's decision finds timing 2 with the deadline reached.
            set_awake_clock(&clock, 3);
        }
        s.resume();
        // RETRY: the decision found timing i; it ends before the next probe.
        until("the gate's next window", &paused_or_done);
        if !gate_alive() {
            ended = true;
            break;
        }
        s.wait_paused();
        std::fs::write(t.join(format!("end{i}")), "").unwrap();
        assert_eq!(timings[i].wait().unwrap().code(), Some(0));
        s.resume();
    }
    assert!(ended, "the gate never refused over 12 handovers");
    assert_eq!(g.wait().unwrap().code(), Some(1), "{}", gate_log());
    assert!(
        gate_log().contains("refused: CDO timings still ran after 3 s"),
        "not refused at the check after a decision: {}",
        gate_log()
    );
    assert_eq!(cargo_log(), "", "it built");
    for (i, _) in timings.iter().enumerate() {
        let _ = std::fs::write(t.join(format!("end{i}")), "");
    }
}

/// ⟨TLS-135 review r3, sol and Fable⟩ A real `ci-steps all` (its steps
/// stubbed) waits for its background build quietly. The order that deadlocked:
/// the build records itself and is held (the ENTER hook, for `ci-steps build`
/// only) while the run's `test` step ends and the run reaches its join (TLS-325:
/// with no fresh admission before it); a timing begins (it counts the held build); the build then
/// sees the timing and parks. The timing must begin (the run is quiet at its
/// join), the build then runs after it, and the run ends green.
///
/// Mutation (2026-11-26): the join a plain `wait "$build_pid"` again -> the
/// timing counts the run, which waits for the build, which waits for the
/// timing: the timing is refused (red); restored, green. (r4: with the join
/// marker the same break is red at "the run is quiet at its join".) (r7,
/// Fable) the ending keeper timing not skipped (then `timing_ending`, now
/// `timing_releasing`) -> after its perf-bounds
/// step the run waits for the step's ending timing ("waiting for the CDO
/// timing", red); restored, green.
#[test]
fn cdo_slot_ci_steps_all_waits_for_its_build_quietly() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let repo = t.join("repo");
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    std::fs::write(
        repo.join("tests/perf_bounds.rs"),
        "mod release_checks {\n    #[test]\n    fn t() {}\n}\n",
    )
    .unwrap();
    crate::git::run(&repo, &["init", "-q"]);
    let grammar = t.join("grammar");
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    let bin = t.join("perf-bounds-stand-in");
    std::fs::write(
        &bin,
        "#!/bin/bash\nif [ \"$1\" = --list ]; then\n\
         case \" $* \" in *\" --ignored \"*) exit 0 ;; esac\n\
         echo 'release_checks::t: test'; exit 0\nfi\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (gs, bs, td) = (
        grammar.display().to_string(),
        bin.display().to_string(),
        t.join("target").display().to_string(),
    );
    let log = t.join("all.log");
    let go = t.join("go").display().to_string();
    let mut all = Reap(
        gate_cmd(
            &s,
            &gate,
            &format!("{script} all"),
            &[],
            &[
                ("TREE_SITTER_AL_PATH", gs.as_str()),
                ("CI_STEPS_PERF_BOUNDS_BIN", bs.as_str()),
                NO_HOST_PRESSURE,
                ("CARGO_TARGET_DIR", td.as_str()),
                ("CDO_SLOT_TEST_PAUSE_ENTER_S", "60"),
                ("CDO_SLOT_TEST_PAUSE_ENTER_NAME", "ci-steps build"),
                ("TLS135_HOLD", go.as_str()),
                ("TLS135_HOLD_CMD", "test"),
            ],
        )
        .current_dir(&repo)
        .stdout(log_file(&log))
        .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .spawn()
        .unwrap(),
    );
    // The build is held after its record. The run's test step is held at its
    // last cargo call. The run is quiet from the test step to the end of its
    // join: ⟨TLS-325⟩ a fresh admission in between (its record written again: a
    // new file) could wait behind a timing with a result in hand.
    s.wait_paused();
    until("the run's test step runs its last cargo call", &|| {
        t.join("test-running").exists()
    });
    let pid = all.id();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let start = stat
        .rsplit_once(") ")
        .unwrap()
        .1
        .split(' ')
        .nth(19)
        .unwrap()
        .to_string();
    let name = format!("{pid}.{start}");
    let record = s.dir().join("entries").join(&name);
    let ino = |p: &std::path::Path| {
        std::fs::metadata(p)
            .map(|m| std::os::unix::fs::MetadataExt::ino(&m))
            .ok()
    };
    let before = ino(&record);
    assert!(before.is_some(), "precondition: the run is recorded");
    std::fs::write(t.join("go"), "").unwrap();
    until("the run is quiet at its join", &|| {
        s.dir().join("quiet").join(&name).exists()
    });
    // HANG, not 10 s: the held build counts until it is resumed and parks,
    // which outlasted 10 s beside a release build (TLS-150). The deadlock (the
    // break) never lets the timing begin: `until` below fails it.
    let mut timing = test_timing(&s, &[("CDO_SLOT_TIMED_WAIT_S", "300")]);
    until("the timing has its lock", &|| {
        s.run("probe", &["status"], &[])
            .1
            .contains("timed by lane since")
    });
    s.resume();
    let tid = timing.id();
    until(
        "the timing begins while the run waits for its build",
        &|| {
            let st = std::fs::read_to_string(format!("/proc/{tid}/stat")).unwrap_or_default();
            if st.rsplit_once(") ").is_none_or(|(_, r)| r.starts_with('Z')) {
                panic!(
                    "the timing ended without beginning: {}",
                    std::fs::read_to_string(&log).unwrap_or_default()
                );
            }
            t.join("on").exists()
        },
    );
    // The timing began, so the test step (a counted entry) has ended.
    assert_eq!(ino(&record), before, "admitted afresh before its join");
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
    // The build's next decision passes the ENTER hook again: let it through.
    s.resume();
    let code = all.wait().unwrap().code();
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(code, Some(0), "{text}");
    assert!(!cargo_log().contains("beside"), "{}", cargo_log());
    // Review r7 (Fable): after its perf-bounds step the run does not wait for
    // the step's own ending timing (its keeper lets go within 2 s).
    let after = text
        .split("=== ci-steps: perf-bounds ===")
        .nth(1)
        .unwrap_or("");
    // No wait at all, not even one that ends at once ("the CDO timing ended").
    assert!(
        !after.contains("waiting for the CDO timing") && !after.contains("the CDO timing ended"),
        "the run waited for its perf-bounds step's ending timing: {after}"
    );
}

/// ⟨TLS-135 review r3, sol⟩ After a quiet step a run is admitted afresh before
/// it works on in its own shell: a timing may have skipped it while it was
/// quiet. A run whose step ends under such a timing waits (here: refuses after
/// 1 s) and builds nothing.
///
/// Mutation (2026-11-26): the fresh admission dropped from `build_step` -> the
/// run's own cargo runs beside the timing (red); restored, green.
#[test]
fn cdo_slot_a_run_is_admitted_afresh_after_a_quiet_step() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    let td = t.display().to_string();
    let entry_lib = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry");
    let body = format!(
        "source '{entry_lib}'; build_entry run || exit 9; \
         build_step bash -c 'touch {td}/stepping; {w_go}'; \
         cargo fmt; echo done >{td}/worked-on",
        w_go = wait_for(&format!("{td}/go"))
    );
    let mut run = Reap(
        gate_shell(&s, &gate, &script, &body, &[("CDO_SLOT_ENTRY_WAIT_S", "1")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the run's step runs", &|| t.join("stepping").exists());
    let mut timing = test_timing(&s, &[]);
    until("the timing begins beside the quiet run", &|| {
        t.join("on").exists()
    });
    std::fs::write(t.join("go"), "").unwrap();
    assert_eq!(run.wait().unwrap().code(), Some(1));
    assert!(!t.join("worked-on").exists(), "the run worked on");
    assert_eq!(cargo_log(), "", "the run built beside the timing");
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.wait().unwrap().code(), Some(0));
}

/// ⟨TLS-135 review r3, Fable⟩ `build_step` leaves the quiet state after its
/// step: a run alive after a step is counted by a timing again. And a run whose
/// quiet state cannot be removed stops (exit 1) rather than work on.
///
/// Mutations (2026-11-26), each red, restored, green: `quiet off` not run (its
/// result taken as success) -> the run stays skipped, the timing begins (exit
/// 0); the `exit 1` after a failed `quiet off` dropped -> the run works on.
#[test]
fn cdo_slot_build_step_leaves_the_quiet_state() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let entry_lib = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry");
    let body = format!(
        "source '{entry_lib}'; build_entry run || exit 9; build_step true; \
         touch {td}/ready; sleep 600"
    );
    let run = Reap(
        gate_shell(&s, &gate, &script, &body, &[])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the run is past its step", &|| t.join("ready").exists());
    let (code, text) = s.run(
        "A",
        &["run", "lane", "timing", "--timed", "--", "true"],
        &[("CDO_SLOT_TIMED_WAIT_S", "1")],
    );
    assert_eq!(code, Some(6), "the run stayed quiet after its step: {text}");
    assert!(text.contains("(entry)"), "{text}");
    drop(run);

    // `quiet off` cannot remove the state (its folder is read-only).
    let body = format!(
        "source '{entry_lib}'; build_entry run2 || exit 9; \
         build_step bash -c 'chmod a-w \"$CDO_SLOT_DIR/quiet\"'; echo on >{td}/worked-on"
    );
    let out = gate_shell(&s, &gate, &script, &body, &[]).output().unwrap();
    let quiet = s.dir().join("quiet");
    std::fs::set_permissions(&quiet, std::fs::Permissions::from_mode(0o755)).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("could not leave the quiet state"), "{text}");
    assert!(!t.join("worked-on").exists(), "the run worked on: {text}");
}

/// ⟨TLS-135 review r4, sol⟩ A run that cannot go quiet (here `quiet` is a file,
/// so its folder cannot be made) does not run its step: counted while it waits
/// for the step, it could wait on the timing that waits for it. It stops with
/// exit 1 before the step.
///
/// Mutation (2026-11-26): a failed `quiet on` only said, the step run anyway
/// (r3's behaviour) -> the step runs (red); restored, green.
#[test]
fn cdo_slot_build_step_does_not_run_a_step_it_cannot_wait_for_quietly() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    std::fs::create_dir_all(s.dir()).unwrap();
    std::fs::write(s.dir().join("quiet"), "").unwrap();
    let entry_lib = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry");
    let body = format!(
        "source '{entry_lib}'; build_entry run || exit 9; build_step touch {td}/stepped; exit 0"
    );
    let out = gate_shell(&s, &gate, &script, &body, &[]).output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("could not go quiet"), "{text}");
    assert!(!t.join("stepped").exists(), "the step ran: {text}");
}

/// ⟨TLS-149⟩ For a real `ci-steps perf-bounds` in a slot: no host pressure to
/// read, so it does not wait for the real host to calm (up to 600 s).
const NO_HOST_PRESSURE: (&str, &str) = ("CDO_SPEED_HOST_PRESSURE_FILE", "/dev/null");

/// A stand-in `perf_bounds` binary for `ci-steps perf-bounds`
/// (CI_STEPS_PERF_BOUNDS_BIN): it lists as many timing tests as
/// tests/perf_bounds.rs declares, and its run sleeps 1 s.
fn perf_bounds_stand_in(s: &Slot) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/perf_bounds.rs"))
        .unwrap();
    let declared = src
        .split_once("\nmod release_checks")
        .unwrap()
        .1
        .lines()
        .filter(|l| l.trim() == "#[test]")
        .count();
    let bin = s.0.path().join("perf-bounds-stand-in");
    std::fs::write(
        &bin,
        format!(
            "#!/usr/bin/env bash\n\
             if [ \"$1\" = --list ]; then\n\
             case \" $* \" in *\" --ignored \"*) exit 0 ;; esac\n\
             for ((i = 0; i < {declared}; i++)); do echo \"release_checks::t$i: test\"; done; exit 0\n\
             fi\nsleep 1\nexit 0\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// ⟨TLS-135 review r4, r6, r7⟩ Two real `ci-steps perf-bounds` (a stand-in
/// test binary) sharing one hold (its token): each counted the other's
/// `ci-steps` as a build and both were refused after CDO_SLOT_TIMED_WAIT_S.
/// Now one times, and the other is refused at once ("another timing runs in
/// this slot"). Forced (review r7, Fable): the first is held in the timing gate
/// after its check (the TIMED_GATE hook) while the second waits at the gate;
/// only then does the first publish.
///
/// Mutations (2026-11-26), each red, restored, green: the gate not passed
/// (r6: `entry_turn` not called) -> both refused after 20 s, (1, 1); (r7) the
/// check made before the gate is taken -> both checked before either
/// published (red); (r7) `timing_gate` not called -> the hold in the gate is
/// never reached (red).
#[test]
fn cdo_slot_two_perf_bounds_in_one_hold_one_is_refused() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let bin = perf_bounds_stand_in(&s);
    let holder = sleeper();
    let hpid = holder.id().to_string();
    let token = ("CDO_SLOT_TOKEN", "tls135-shared");
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "landing", "--bind", &hpid],
        &[token],
    );
    assert_eq!(code, Some(0), "{text}");
    let bin_s = bin.display().to_string();
    let lane = |i: usize| {
        Reap(
            gate_cmd(
                &s,
                &gate,
                &format!("{script} perf-bounds"),
                &[],
                &[
                    ("CI_STEPS_PERF_BOUNDS_BIN", bin_s.as_str()),
                    NO_HOST_PRESSURE,
                    token,
                    ("CDO_SLOT_BUILD_SCRIPTS", script.as_str()),
                    // HANG, not 20 s (TLS-150): a drain that must outlast the
                    // other party's end under a gate's load; a break still ends
                    // in a refusal, after it.
                    ("CDO_SLOT_TIMED_WAIT_S", "300"),
                    ("CDO_SLOT_TEST_PAUSE_TIMED_GATE_S", "60"),
                ],
            )
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdout(log_file(&t.join(format!("pb{i}.log"))))
            .stderr(
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(t.join(format!("pb{i}.log")))
                    .unwrap(),
            )
            .spawn()
            .unwrap(),
        )
    };
    let mut a = lane(1);
    let mut b = lane(2);
    // One is held in the gate after its check; the other has the gate open
    // (it waits for it). Both acquires carry the reason in their argv.
    let gate_lock = s.dir().join("timing-gate.lock");
    let at_gate = || {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
            .filter(|e| {
                let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
                String::from_utf8_lossy(&cmd).contains("perf-bounds timing")
                    && std::fs::read_dir(e.path().join("fd")).is_ok_and(|d| {
                        d.flatten()
                            .any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l == gate_lock))
                    })
            })
            .count()
    };
    s.wait_paused();
    until("the other waits at the gate", &|| at_gate() >= 2);
    s.resume();
    // A second hold of the hook (only if the check came before the gate: the
    // mutant) is let through too, so the test ends either way.
    let offered = std::time::Instant::now();
    while offered.elapsed().as_secs() < 3 {
        let found = std::fs::read_dir(s.dir())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("paused."));
        if found {
            s.wait_paused();
            s.resume();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let (ca, cb) = (a.wait().unwrap().code(), b.wait().unwrap().code());
    let logs = format!(
        "{}\n---\n{}",
        std::fs::read_to_string(t.join("pb1.log")).unwrap_or_default(),
        std::fs::read_to_string(t.join("pb2.log")).unwrap_or_default()
    );
    // Waiting on each other ends in two refusals (exit 1) at the wait: the
    // exits and the prompt refusal's message say which happened.
    let mut codes = [ca, cb];
    codes.sort();
    assert_eq!(codes, [Some(0), Some(1)], "{logs}");
    assert!(
        logs.contains("refused: another timing runs in this slot"),
        "{logs}"
    );
    drop(holder);
}

/// ⟨TLS-135 review r5, sol and Fable⟩ A `ci-steps perf-bounds` run under its
/// own outer timing (`cdo-slot run ... --timed -- ci-steps perf-bounds`) does
/// not wait for that timing to end: it waits for this command. It shares the
/// hold and times as before.
///
/// Mutation (2026-11-26): the start's check (then `entry_turn`, now the timing
/// gate's) waiting for any timing (`timed_now`, as in r4) -> it waits for the
/// outer timing and is refused after its 20 s (red);
/// restored, green. (r6) its first check by `timed_now` -> refused at once,
/// exit 1 (red); restored, green.
#[test]
fn cdo_slot_perf_bounds_under_its_own_timed_run_does_not_wait_for_it() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let bin = perf_bounds_stand_in(&s);
    let bin_s = bin.display().to_string();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    let out = s
        .cmd(
            "A",
            &[
                "run",
                "lane",
                "outer",
                "--timed",
                "--",
                "bash",
                &gate_script,
                "perf-bounds",
            ],
            &[
                ("PATH", &path),
                ("CI_STEPS_PERF_BOUNDS_BIN", &bin_s),
                NO_HOST_PRESSURE,
                // HANG, not 20 s (TLS-150): a drain that must outlast the
                // other party's end under a gate's load; a break still ends
                // in a refusal, after it.
                ("CDO_SLOT_TIMED_WAIT_S", "300"),
            ],
        )
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("ci-steps: perf-bounds timing:"), "{text}");
}

/// ⟨TLS-135 review r6, sol⟩ sol's interleaving: in one hold (its token), a
/// foreign `ci-steps perf-bounds` F is past its acquire (the ACQUIRED hook holds
/// it) when an outer timed `run` begins; F then meets the outer timing; only
/// after that does the outer command start its own `perf-bounds` N. Under r5, F
/// waited for the outer timing keeping the turn, N needed the turn before it
/// could see the outer timing was its own, and the outer timing waited for N:
/// N was refused after its wait. Now F is refused at once and keeps nothing;
/// N times under its own outer timing and the run ends green. And (r7, sol) F,
/// refused, ends before the outer timing does: no fresh admission parks it
/// behind the timing that refused it.
///
/// Mutations (2026-11-26), each red, restored, green: r5's `scripts/cdo-slot`
/// (cd829e9a1: F waits keeping the turn) -> N is refused, the outer run exits 1;
/// (r7) a refused perf-bounds re-admitted (`build_quiet_end` for
/// `build_quiet_stop`) -> F waits behind the outer timing past 15 s.
#[test]
fn cdo_slot_a_foreign_entry_timing_keeps_no_turn_from_a_nested_one() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let bin = perf_bounds_stand_in(&s);
    let bin_s = bin.display().to_string();
    let token = ("CDO_SLOT_TOKEN", "tls135-nested");
    let holder = sleeper();
    let hpid = holder.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "landing", "--bind", &hpid],
        &[token],
    );
    assert_eq!(code, Some(0), "{text}");
    let flog = t.join("foreign.log");
    let mut foreign = Reap(
        gate_cmd(
            &s,
            &gate,
            &format!("{script} perf-bounds"),
            &[],
            &[
                ("CI_STEPS_PERF_BOUNDS_BIN", bin_s.as_str()),
                NO_HOST_PRESSURE,
                token,
                ("CDO_SLOT_TEST_PAUSE_ACQUIRED_S", "60"),
                // HANG, not 20 s (TLS-150): a drain that must outlast the
                // other party's end under a gate's load; a break still ends
                // in a refusal, after it.
                ("CDO_SLOT_TIMED_WAIT_S", "300"),
                // Past the watchdog: a parked F never ends by itself (the
                // order check below; TLS-150).
                ("CDO_SLOT_ENTRY_WAIT_S", "900"),
            ],
        )
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdout(log_file(&flog))
        .stderr(
            std::fs::OpenOptions::new()
                .append(true)
                .open(&flog)
                .unwrap(),
        )
        .spawn()
        .unwrap(),
    );
    s.wait_paused();
    // The outer timed run; its command waits for `go`, then runs N.
    let gate_script = gate.join(&script).display().to_string();
    let body = format!(
        "touch {td}/outer-on; {w_go}; bash '{gate_script}' perf-bounds",
        w_go = wait_for(&format!("{td}/go"))
    );
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let olog = t.join("outer.log");
    let mut outer = Reap(
        s.cmd(
            "L",
            &["run", "lane", "outer", "--timed", "--", "bash", "-c", &body],
            &[
                token,
                ("PATH", &path),
                ("CI_STEPS_PERF_BOUNDS_BIN", &bin_s),
                NO_HOST_PRESSURE,
                // HANG, not 20 s (TLS-150): a drain that must outlast the
                // other party's end under a gate's load; a break still ends
                // in a refusal, after it.
                ("CDO_SLOT_TIMED_WAIT_S", "300"),
            ],
        )
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdout(log_file(&olog))
        .stderr(
            std::fs::OpenOptions::new()
                .append(true)
                .open(&olog)
                .unwrap(),
        )
        .spawn()
        .unwrap(),
    );
    until("the outer timing runs", &|| t.join("outer-on").exists());
    // F goes on and meets the outer timing: it is refused.
    s.resume();
    until("F met the outer timing", &|| {
        std::fs::read_to_string(&flog)
            .unwrap_or_default()
            .contains("another timing runs in this slot")
    });
    // Review r7 (sol): F, refused, ends at once: before the outer timing ends
    // (no fresh admission that parks behind it).
    // An order, not a clock (TLS-150): the outer timing cannot end before
    // `go`, which comes only after F ended. An F that waited behind it waits
    // for ever, until the slot's watchdog kills it (no exit 1).
    let foreign_code = foreign.wait().unwrap().code();
    std::fs::write(t.join("go"), "").unwrap();
    let code = outer.wait().unwrap().code();
    let text = std::fs::read_to_string(&olog).unwrap_or_default();
    assert_eq!(code, Some(0), "the nested perf-bounds: {text}");
    assert!(text.contains("ci-steps: perf-bounds timing:"), "{text}");
    assert_eq!(
        foreign_code,
        Some(1),
        "the refused perf-bounds waited behind the outer timing"
    );
    let f = std::fs::read_to_string(&flog).unwrap_or_default();
    assert!(
        f.contains("refused: another timing runs in this slot"),
        "{f}"
    );
    drop(holder);
}

/// ⟨TLS-135 review r7, sol⟩ Every timed start passes one gate: a real `ci-steps
/// perf-bounds` and a plain `cdo-slot run --timed` in one hold (its token), in
/// both orders, each held at the publication point (the TIMED_GATE hook) while
/// the other starts. The first one's timing runs; the second is refused at once
/// ("another timing runs in this slot"), never published beside it.
///
/// Mutations (2026-11-26, on r7's rule, each red, restored, green): the check
/// ignoring a running perf-bounds timing when the new one is not an entry ->
/// in order 1 the run publishes beside the perf-bounds; the check ignoring a
/// running plain timing when the new one is an entry -> in order 2 the
/// perf-bounds times beside the run. (r8: one rule for all, any foreign timing
/// refuses; the gate's check dropped -> order 1 red.)
#[test]
fn cdo_slot_every_timed_start_passes_one_gate_in_both_orders() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let bin = perf_bounds_stand_in(&s);
    let bin_s = bin.display().to_string();
    let token = ("CDO_SLOT_TOKEN", "tls135-gate");
    let holder = sleeper();
    let hpid = holder.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "landing", "--bind", &hpid],
        &[token],
    );
    assert_eq!(code, Some(0), "{text}");
    let perf_bounds = |log: &std::path::Path, hook: &str, secs: &str| {
        Reap(
            gate_cmd(
                &s,
                &gate,
                &format!("{script} perf-bounds"),
                &[],
                &[
                    ("CI_STEPS_PERF_BOUNDS_BIN", bin_s.as_str()),
                    NO_HOST_PRESSURE,
                    token,
                    (hook, secs),
                ],
            )
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdout(log_file(log))
            .stderr(std::fs::OpenOptions::new().append(true).open(log).unwrap())
            .spawn()
            .unwrap(),
        )
    };
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
    // A process whose command line holds `marker` has the gate open (it waits
    // for it: the other one holds it, paused).
    let gate_lock = s.dir().join("timing-gate.lock");
    let at_gate = |marker: &str| {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
            .any(|e| {
                let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
                String::from_utf8_lossy(&cmd).contains(marker)
                    && std::fs::read_dir(e.path().join("fd")).is_ok_and(|d| {
                        d.flatten()
                            .any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l == gate_lock))
                    })
            })
    };

    // Order 1: the perf-bounds is at its publication when the run starts.
    let plog = t.join("pb1.log");
    let mut pb = perf_bounds(&plog, "CDO_SLOT_TEST_PAUSE_TIMED_GATE_S", "60");
    s.wait_paused();
    let run = s
        .cmd(
            "L",
            &["run", "lane", "plain", "--timed", "--", "true"],
            &[token],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The run waits for the gate; the perf-bounds then publishes.
    until("the run waits at the gate", &|| at_gate("plain"));
    s.resume();
    let out = run.wait_with_output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(6),
        "the run beside the perf-bounds: {text}\nperf-bounds: {}",
        read(&plog)
    );
    assert!(
        text.contains("refused: another timing runs in this slot"),
        "{text}"
    );
    assert_eq!(pb.wait().unwrap().code(), Some(0), "{}", read(&plog));

    // Order 2: the run is at its publication when the perf-bounds starts.
    let td = t.display().to_string();
    let body = format!("touch {td}/run-on; sleep 8");
    let mut run = Reap(
        s.cmd(
            "L",
            &[
                "run", "lane", "plain2", "--timed", "--", "bash", "-c", &body,
            ],
            &[token, ("CDO_SLOT_TEST_PAUSE_TIMED_GATE_S", "60")],
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap(),
    );
    s.wait_paused();
    let plog = t.join("pb2.log");
    let mut pb = perf_bounds(&plog, "CDO_SLOT_TEST_PAUSE_TIMED_GATE_S", "");
    // The perf-bounds is admitted (nothing is published yet) and waits for the
    // gate; then the run publishes.
    until("the perf-bounds waits at the gate", &|| {
        at_gate("perf-bounds timing")
    });
    s.resume();
    let code = pb.wait().unwrap().code();
    let text = read(&plog);
    assert_eq!(code, Some(1), "the perf-bounds beside the run: {text}");
    assert!(
        text.contains("refused: another timing runs in this slot"),
        "{text}"
    );
    // Checked once the run has ended (review r8, sol: the refusal may come
    // before the run's drain or command).
    assert_eq!(run.wait().unwrap().code(), Some(0));
    assert!(
        t.join("run-on").exists(),
        "precondition: the run's timing began"
    );

    // Order 3 (review r7, Fable's cycle): the perf-bounds already has its
    // timing (drained, held before its go) when the run starts.
    let plog = t.join("pb3.log");
    let mut pb = perf_bounds(&plog, "CDO_SLOT_TEST_PAUSE_GO_S", "60");
    s.wait_paused();
    let out = s
        .cmd(
            "L",
            &["run", "lane", "plain3", "--timed", "--", "true"],
            &[token],
        )
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(6),
        "the run beside the perf-bounds' timing: {text}"
    );
    assert!(
        text.contains("refused: another timing runs in this slot"),
        "{text}"
    );
    s.resume();
    assert_eq!(pb.wait().unwrap().code(), Some(0), "{}", read(&plog));
    drop(holder);
}

/// ⟨TLS-135 review r7, Fable⟩ The timing gate covers the check and the
/// publication only, never the drain: a timing whose drain waits for a build
/// does not keep a second timing out of the gate. The second gets the gate at
/// once and is refused there at once (r8: one timing at a time), long before
/// the first's drain ends.
///
/// Mutation (2026-11-26): the gate closed at the end of `timed_start` (after
/// the drain) instead of right after the publication -> the second timing gets
/// exit 5, "the timing gate ... stayed held" (red; on r7's rule); restored,
/// green.
#[test]
fn cdo_slot_the_timing_gate_is_not_held_across_a_drain() {
    let s = Slot::new();
    let fake_name = format!("t135d{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let names = ("CDO_SLOT_BUILD_NAMES", fake_name.as_str());
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let build = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let t1 = sleeper();
    let t1pid = t1.id().to_string();
    // The first timing drains, waiting for the build, for longer than this
    // test runs (its drain never ends here).
    let mut first = s.bg(
        "A",
        &["acquire", "lane", "first", "--bind", &t1pid, "--timed"],
        &[names, ("CDO_SLOT_TIMED_WAIT_S", "600")],
    );
    until("the first timing is published", &|| {
        s.run("probe", &["status"], &[]).1.contains("(first)")
    });
    let t2 = sleeper();
    let t2pid = t2.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "second", "--bind", &t2pid, "--timed"],
        &[
            names,
            ("CDO_SLOT_LOCK_WAIT_S", "2"),
            ("CDO_SLOT_TIMED_WAIT_S", "3"),
        ],
    );
    assert_eq!(code, Some(6), "{text}");
    assert!(
        text.contains("refused: another timing runs in this slot"),
        "{text}"
    );
    // The second was answered while the first still drains: an order, not a
    // clock (TLS-135: "< 20 s" failed at 27 s under a landing's load). A gate
    // held across the drain answers only after the gate wait (exit 5).
    assert!(
        first.0.try_wait().unwrap().is_none(),
        "the first timing's drain ended before the second was answered"
    );
    drop(build);
    drop(first);
    drop(t1);
    drop(t2);
    // ⟨TLS-370⟩ Release refuses while the first timing still ends.
    until("no timing", &|| s.probe().ends_with("timed=0"));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r8, sol⟩ Two sibling `cdo-slot run --timed` in one hold
/// (its token), each of whose command runs a gate (`ci-steps fmt`): under r7
/// both timings were allowed, each gate parked behind the other's timing, and
/// each timing waited for its own command. One timing at a time: the second
/// run is refused at once, and the first's gate runs under its own timing.
///
/// Mutation (2026-11-27): the timing gate's check dropped -> both timings run
/// and the second sibling is not refused (exit 0, red); restored, green.
#[test]
fn cdo_slot_two_sibling_timed_runs_never_wait_on_each_other() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let token = ("CDO_SLOT_TOKEN", "tls135-siblings");
    let holder = sleeper();
    let hpid = holder.id().to_string();
    let (code, text) = s.run(
        "L",
        &["acquire", "land", "landing", "--bind", &hpid],
        &[token],
    );
    assert_eq!(code, Some(0), "{text}");
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    // Each command: say it runs, wait for `go`, run its gate, keep its result.
    let sibling = |i: usize| {
        let body = format!(
            "touch {td}/on{i}; {w_go}; \
             bash '{gate_script}' fmt; echo $? >{td}/rc{i}.w; mv {td}/rc{i}.w {td}/rc{i}",
            w_go = wait_for(&format!("{td}/go"))
        );
        let log = t.join(format!("sib{i}.log"));
        Reap(
            s.cmd(
                "L",
                &[
                    "run",
                    "lane",
                    &format!("sib{i}"),
                    "--timed",
                    "--",
                    "bash",
                    "-c",
                    &body,
                ],
                &[token, ("PATH", &path), ("CDO_SLOT_ENTRY_WAIT_S", "3")],
            )
            .stdout(log_file(&log))
            .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
            .spawn()
            .unwrap(),
        )
    };
    let mut a = sibling(1);
    until("the first sibling's timing runs", &|| {
        t.join("on1").exists()
    });
    let mut b = sibling(2);
    // The second either is refused (it ends) or runs beside the first (its
    // command starts: on2) while the first waits for `go`: an event, not a
    // time (TLS-150: a 10 s cap let a loaded second sibling reach the gate
    // only after the first had ended, and start then, rightly).
    let bid = b.0.id();
    until("the second sibling is refused or runs beside", &|| {
        t.join("on2").exists() || !running(bid)
    });
    std::fs::write(t.join("go"), "").unwrap();
    let code_b = b.wait().unwrap().code();
    let text_b = std::fs::read_to_string(t.join("sib2.log")).unwrap_or_default();
    let code_a = a.wait().unwrap().code();
    let rc1 = std::fs::read_to_string(t.join("rc1")).unwrap_or_default();
    assert_eq!(code_b, Some(6), "the second sibling's timing: {text_b}");
    assert!(
        text_b.contains("refused: another timing runs in this slot"),
        "{text_b}"
    );
    assert_eq!(
        rc1.trim(),
        "0",
        "the first sibling's gate under its own timing"
    );
    assert_eq!(code_a, Some(0));
    drop(holder);
}

/// ⟨TLS-135 review r8, sol⟩ A `run --timed` whose wrapper is killed while its
/// command lives: the command keeps the timing (it inherited the locks), and
/// a gate it then starts owns that timing (it has the timing's id lock file
/// open, inherited: review r10, sol), so it runs instead of waiting for
/// itself.
///
/// Mutation (2026-11-27, r8): the `cmd_pid` own-line test dropped from
/// `timing_scan` -> the gate waits for its own timing and refuses after 2 s
/// (red); restored, green. (r10) the open-file owner dropped from
/// `timing_scan` -> the same (red); restored, green.
#[test]
fn cdo_slot_a_timed_runs_command_outlives_its_killed_wrapper() {
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    let body = format!(
        "touch {td}/on; {w_go}; \
         bash '{gate_script}' fmt; echo $? >{td}/rc.w; mv {td}/rc.w {td}/rc",
        w_go = wait_for(&format!("{td}/go"))
    );
    let mut wrapper = s.bg(
        "A",
        &["run", "lane", "outer", "--timed", "--", "bash", "-c", &body],
        &[("PATH", &path), ("CDO_SLOT_ENTRY_WAIT_S", "2")],
    );
    until("the timed command runs", &|| t.join("on").exists());
    wrapper.0.kill().unwrap();
    wrapper.0.wait().unwrap();
    assert!(
        s.probe().ends_with("timed=1"),
        "precondition: the command keeps the timing"
    );
    std::fs::write(t.join("go"), "").unwrap();
    until("the command's gate ended", &|| t.join("rc").exists());
    let rc = std::fs::read_to_string(t.join("rc")).unwrap_or_default();
    assert_eq!(rc.trim(), "0", "the gate waited for its own timing");
}

/// ⟨TLS-135 review r8, sol⟩ A keeper never has the timing gate, not even in its
/// first moment (the KEEPER hook holds it there, before it closes its caller's
/// descriptors): one stopped there kept every later timed start out.
///
/// Mutation (2026-11-27, r8): the gate's close dropped from spawn_keeper's
/// launch -> the held keeper has `timing-gate.lock` open (red); restored,
/// green. (r10: the keeper now starts after timed_start_now closed the gate)
/// that close moved after the keeper's start -> the same (red); restored,
/// green.
#[test]
fn cdo_slot_a_keeper_is_launched_without_the_timing_gate() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut timed = s.bg(
        "A",
        &["acquire", "lane", "keeper", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_KEEPER_S", "60")],
    );
    let paused = || -> Option<u32> {
        std::fs::read_dir(s.dir()).ok()?.flatten().find_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("paused.")?
                .parse()
                .ok()
        })
    };
    until("the keeper is held in its first moment", &|| {
        paused().is_some()
    });
    let k = paused().unwrap();
    let gate_lock = s.dir().join("timing-gate.lock");
    let has_gate = std::fs::read_dir(format!("/proc/{k}/fd"))
        .unwrap()
        .flatten()
        .any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l == gate_lock));
    s.wait_paused();
    s.resume();
    assert!(
        !has_gate,
        "the keeper was launched with the timing gate open"
    );
    assert_eq!(timed.0.wait().unwrap().code(), Some(4));
    drop(tm);
    until("no timing", &|| s.probe() == "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-365 review r2, sol⟩ A keeper never has a descriptor of its caller, not
/// even in its first moment (the KEEPER hook holds it there, before its own
/// close): one that had another hold's id file open was taken for that hold's
/// keeper when that hold was ended. The caller here has a file open on fd 7
/// (not close-on-exec), as a caller holding another lock would.
///
/// Proof: /work/.al-sem/tools-notes/tls365/proofs.md.
#[test]
fn cdo_slot_a_keeper_is_launched_without_its_callers_descriptors() {
    use std::os::unix::io::AsRawFd;
    use std::os::unix::process::CommandExt;
    let s = Slot::new();
    let lock = s.0.path().join("callers-lock");
    let f = std::fs::File::create(&lock).unwrap();
    let raw = f.as_raw_fd();
    let mut cmd = s.cmd(
        "A",
        &["acquire", "lane", "with a caller's lock"],
        &[("CDO_SLOT_TEST_PAUSE_KEEPER_S", "60")],
    );
    // SAFETY: dup2(2) only, which is async-signal-safe; it leaves fd 7 open
    // across exec.
    unsafe {
        cmd.pre_exec(move || {
            // dup2 onto itself would keep close-on-exec: clear it then.
            let r = if raw == 7 {
                libc::fcntl(7, libc::F_SETFD, 0)
            } else {
                libc::dup2(raw, 7)
            };
            if r < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut acq = Reap(
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let paused = || -> Option<u32> {
        std::fs::read_dir(s.dir()).ok()?.flatten().find_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("paused.")?
                .parse()
                .ok()
        })
    };
    until("the keeper is held in its first moment", &|| {
        paused().is_some()
    });
    let k = paused().unwrap();
    let has = |pid: u32| {
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .flatten()
            .any(|e| std::fs::read_link(e.path()).is_ok_and(|l| l == lock))
    };
    let keeper_has = has(k);
    // Precondition: the caller itself had it (so there was one to inherit).
    let caller_had = has(acq.0.id());
    s.wait_paused();
    s.resume();
    assert!(caller_had, "precondition: the acquire has the file open");
    assert!(
        !keeper_has,
        "the keeper was launched with its caller's descriptor"
    );
    assert_eq!(acq.0.wait().unwrap().code(), Some(0));
    drop(f);
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r10, sol⟩ No keeper publishes a timing: its acquire takes
/// and publishes it under the timing gate, and the keeper only inherits it.
/// Here the acquire is killed while its keeper is held in its first moment:
/// the timing stays on (the keeper holds it), a timed start after the kill is
/// refused, and once the keeper sees its acquire gone the timing ends. At no
/// time do two timings run. (Before, the keeper published after its pause,
/// beside a timing taken meanwhile.)
///
/// Mutation (2026-11-27): the acquire closing its copies before the keeper's
/// start (the keeper inherits nothing) -> no timing runs after the kill
/// (red); restored, green.
#[test]
fn cdo_slot_a_killed_acquires_keeper_never_publishes_late() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut killed = s.bg(
        "A",
        &["acquire", "lane", "killed", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_KEEPER_S", "60")],
    );
    s.wait_paused();
    killed.0.kill().unwrap();
    killed.0.wait().unwrap();
    assert!(
        s.probe().ends_with("timed=1"),
        "the keeper holds the timing its acquire published"
    );
    let t2 = sleeper();
    let t2pid = t2.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "later", "--bind", &t2pid, "--timed"],
        &[],
    );
    assert_eq!(
        code,
        Some(6),
        "a timing beside the killed acquire's: {text}"
    );
    s.resume();
    until("the keeper ends the timing", &|| {
        s.probe() == "held=1 own=0 timed=0"
    });
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "after", "--bind", &t2pid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    drop(t2);
    drop(tm);
    until("no timing", &|| s.probe() == "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r10, sol⟩ A retry by the process a timing is bound to is
/// answered at once, before it waits for any hold: with a fresh hold of its
/// own (bound, no token to share it) it waited for ever for a hold that ends
/// only with it. Both a fresh hold and a shared one: exit 4, "already timed
/// ... a duplicate request", no second timing, the first still on.
///
/// Mutation (2026-11-27): the `already_owned` check dropped from `acquire`
/// -> the retry in the fresh hold waits (killed after 10 s, red); restored,
/// green.
#[test]
fn cdo_slot_a_retry_of_its_own_timing_never_waits() {
    let s = Slot::new();
    let slot = std::path::Path::new(SLOT);
    // A fresh hold, bound and unshared.
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "B",
        &["acquire", "lane", "first", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let (code, text, in_time, _) = run_bounded(
        &s,
        slot,
        &[
            "acquire", "lane", "retry", "--wait", "--bind", &tpid, "--timed",
        ],
    );
    assert!(in_time, "the retry waited for its own hold: {text}");
    assert_eq!(code, Some(4), "{text}");
    assert!(text.contains("a duplicate request"), "{text}");
    assert!(s.probe().ends_with("timed=1"), "the first timing ended");
    drop(tm);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");

    // A shared hold (this session's, by hand).
    assert_eq!(s.run("B", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let t2 = sleeper();
    let t2pid = t2.id().to_string();
    let (code, text) = s.run(
        "B",
        &["acquire", "lane", "first", "--bind", &t2pid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    let (code, text, in_time, _) = run_bounded(
        &s,
        slot,
        &[
            "acquire", "lane", "retry", "--wait", "--bind", &t2pid, "--timed",
        ],
    );
    assert!(in_time, "{text}");
    assert_eq!(code, Some(4), "{text}");
    assert!(text.contains("a duplicate request"), "{text}");
    drop(t2);
    until("no timing", &|| s.probe().ends_with("timed=0"));
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r10, sol⟩ A worker left behind by a timed `run` (the run
/// and its command have ended) owns the timing it inherited: a `ci-steps`
/// it starts itself runs at once, instead of waiting for a lock it holds.
///
/// Mutation (2026-11-27): the open-file owner dropped from `timing_scan` ->
/// the worker's gate waits for its own timing and refuses after 2 s (red);
/// restored, green. (r13, its slot on btrfs: `Slot::on_repo_fs`) the lock key
/// taken from `stat` instead of the kernel's lock line, its self-check
/// skipped -> the same (red; the nested test too, while a test on `/tmp`
/// stayed green); restored, green.
#[test]
fn cdo_slot_an_orphan_worker_owns_its_timing() {
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    let worker = format!(
        "( {w_go}; \
         bash '{gate_script}' fmt >{td}/fmt.log 2>&1; echo $? >{td}/rc.w; mv {td}/rc.w {td}/rc ) \
         </dev/null >/dev/null 2>&1 & exit 0",
        w_go = wait_for(&format!("{td}/go"))
    );
    let (code, text) = s.run(
        "A",
        &[
            "run", "lane", "worker", "--timed", "--", "bash", "-c", &worker,
        ],
        &[("PATH", &path), ("CDO_SLOT_ENTRY_WAIT_S", "2")],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        s.probe().ends_with("timed=1"),
        "precondition: the worker keeps the timing"
    );
    std::fs::write(t.join("go"), "").unwrap();
    until("the worker's gate ended", &|| t.join("rc").exists());
    let rc = std::fs::read_to_string(t.join("rc")).unwrap_or_default();
    let fmt = std::fs::read_to_string(t.join("fmt.log")).unwrap_or_default();
    assert_eq!(
        rc.trim(),
        "0",
        "the worker waited for its own timing: {fmt}"
    );
}

/// The stdout and stderr of an ended (or killed and reaped) child spawned
/// with both piped.
fn piped_text(c: &mut std::process::Child) -> String {
    use std::io::Read;
    let mut text = String::new();
    if let Some(mut o) = c.stdout.take() {
        let _ = o.read_to_string(&mut text);
    }
    if let Some(mut e) = c.stderr.take() {
        let _ = e.read_to_string(&mut text);
    }
    text
}

/// [`Slot::cmd`] spawned with stdout and stderr piped.
fn spawn_piped(s: &Slot, session: &str, args: &[&str], env: &[(&str, &str)]) -> Reap {
    Reap(
        s.cmd(session, args, env)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

/// Wait up to [`HANG`] for `c` to end (killed and reaped after); (exit, ended
/// in time, its output).
fn end_within(c: &mut Reap) -> (Option<i32>, bool, String) {
    let asked = std::time::Instant::now();
    while c.0.try_wait().unwrap().is_none() && asked.elapsed() < HANG {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let ended = c.0.try_wait().unwrap();
    if ended.is_none() {
        let _ = c.0.kill();
    }
    let st = c.0.wait().unwrap();
    (st.code(), ended.is_some(), piped_text(&mut c.0))
}

/// ⟨TLS-135 review r11, r12, sol⟩ A timing is provisional until its acquire
/// finished its drain and handoff (its commit point). A retry by the same
/// bound process meanwhile is refused at once ("still starting", exit 6): it
/// is not told "already timed" (the first may still fail, or drain for a
/// build beside it), and it does not wait (a wait could cycle with that
/// drain). Once the first is final, the retry is a duplicate (exit 4).
///
/// Mutation (2026-11-27): every live timing read as final (`scan_once` not
/// asking `commit_final`) -> the retry is told "already timed" (exit 4, red);
/// restored, green.
#[test]
fn cdo_slot_a_retry_of_a_starting_timing_is_refused_at_once() {
    let s = Slot::new();
    let slot = std::path::Path::new(SLOT);
    assert_eq!(s.run("B", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut first = s.bg(
        "B",
        &["acquire", "lane", "first", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_GRACE_S", "60")],
    );
    s.wait_paused();
    let (code, text, in_time, _) = run_bounded(
        &s,
        slot,
        &[
            "acquire", "lane", "retry", "--wait", "--bind", &tpid, "--timed",
        ],
    );
    assert!(in_time, "the retry waited: {text}");
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("still starting"), "{text}");
    s.resume();
    assert_eq!(first.0.wait().unwrap().code(), Some(4));
    let (code, text) = s.run(
        "B",
        &["acquire", "lane", "retry", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    assert!(text.contains("a duplicate request"), "{text}");
    drop(tm);
    until("no timing", &|| s.probe().ends_with("timed=0"));
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r11, sol⟩ A retry queued BEFORE its first acquire
/// published (both bound to one process, no token: the first's fresh hold is
/// not the retry's) ends promptly once the first publishes: `acquire` asks
/// request_verdict at every poll, so it never waits for a hold that ends only
/// with its own process.
///
/// Mutation (2026-11-27): the per-poll request_verdict dropped from
/// `acquire`'s loop -> the retry waits for the first's hold (killed after
/// 15 s, red); restored, green.
#[test]
fn cdo_slot_a_concurrent_retry_ends_once_its_timing_runs() {
    let s = Slot::new();
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut first = s.bg(
        "B",
        &["acquire", "lane", "first", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_ACQUIRED_S", "60")],
    );
    s.wait_paused();
    let queue = s.dir().join("queue");
    let mut retry = spawn_piped(
        &s,
        "B",
        &[
            "acquire", "lane", "retry", "--wait", "--bind", &tpid, "--timed",
        ],
        &[("CDO_SLOT_POLL_S", "1")],
    );
    until("the retry queues behind the first's hold", &|| {
        std::fs::read_dir(&queue)
            .map(|d| d.flatten().count())
            .unwrap_or(0)
            == 1
    });
    s.resume();
    assert_eq!(first.0.wait().unwrap().code(), Some(0));
    let (code, in_time, out) = end_within(&mut retry);
    assert!(in_time, "the retry waited for its own hold: {out}");
    assert!(
        code == Some(4) || code == Some(6),
        "the retry: {code:?} {out}"
    );
    drop(tm);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-135 review r11, r12, sol⟩ Only a descriptor that carries the flock
/// holds a timing: under a timed `run`, a `dup` of the id lock descriptor,
/// with the original closed, still holds it (the command's gate runs at
/// once); an independent open of the same file by an unrelated process holds
/// nothing (its gate waits for the timing; here: refuses after 1 s). Fork
/// inheritance: `cdo_slot_an_orphan_worker_owns_its_timing`.
///
/// Mutation (2026-11-27): holds_lock matching any descriptor on the file's
/// inode (`ino:`), lock or not -> the independent open's gate runs (rc 0,
/// red); restored, green.
#[test]
fn cdo_slot_only_a_descriptor_with_the_lock_holds_a_timing() {
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    let body = format!(
        "tid=$(ls \"$CDO_SLOT_DIR/timings\"); id=$(readlink -f \"$CDO_SLOT_DIR/id/timed.$tid\"); \
         for f in /proc/$$/fd/*; do [ \"$(readlink \"$f\")\" = \"$id\" ] && n=${{f##*/}}; done; \
         eval \"exec 9>&$n $n>&-\"; \
         bash '{gate_script}' fmt >{td}/dup.log 2>&1; echo $? >{td}/duprc; \
         echo \"$id\" >{td}/id.w; mv {td}/id.w {td}/id; {w_done}",
        w_done = wait_for(&format!("{td}/done"))
    );
    let mut run = s.bg(
        "A",
        &["run", "lane", "dup", "--timed", "--", "bash", "-c", &body],
        &[("PATH", &path)],
    );
    until("the dup's gate ran", &|| t.join("id").exists());
    let duprc = std::fs::read_to_string(t.join("duprc")).unwrap_or_default();
    let dup = std::fs::read_to_string(t.join("dup.log")).unwrap_or_default();
    assert_eq!(duprc.trim(), "0", "a dup of the lock descriptor: {dup}");
    let id = std::fs::read_to_string(t.join("id")).unwrap();
    let open = format!("exec 8<'{}'; bash '{gate_script}' fmt", id.trim());
    let out = gate_shell(&s, &gate, &script, &open, &[("CDO_SLOT_ENTRY_WAIT_S", "1")])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "an independent open held the timing: {text}"
    );
    std::fs::write(t.join("done"), "").unwrap();
    run.0.wait().unwrap();
}

/// ⟨TLS-135 review r11, r12, sol⟩ A process whose ANCESTOR holds a timing
/// (here: the exact bound process of a keeper's timing) is related to it but
/// cannot reuse it: it would outlive it. Its timed start is refused at once,
/// before it queues (with no token it would wait for its parent's own hold,
/// which ends only with that parent: a cycle while the parent waits for it).
///
/// Mutation (2026-11-27): request_verdict treating `ancestor` as unrelated
/// -> the child queues behind its parent's hold (no answer in 10 s, red; it
/// never answers, so `until`'s budget fails it since TLS-150); restored, green.
#[test]
fn cdo_slot_a_child_of_a_timings_process_cannot_reuse_it() {
    let s = Slot::new();
    let t = s.0.path();
    let td = t.display().to_string();
    let parent = format!(
        "{w_go}; \
         bash -c 'exec bash \"$0\" acquire lane nested --wait --bind $$ --timed' '{SLOT}' \
         >{td}/child.log 2>&1; echo $? >{td}/rc.w; mv {td}/rc.w {td}/rc; sleep 600",
        w_go = wait_for(&format!("{td}/go"))
    );
    let env_of = s.cmd("B", &["status"], &[("CDO_SLOT_POLL_S", "1")]);
    let mut p = scrubbed(std::process::Command::new("bash"));
    p.args(["-c", &parent]);
    for (k, v) in env_of.get_envs() {
        if let Some(v) = v {
            p.env(k, v);
        }
    }
    let p = Reap(
        p.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let ppid = p.0.id().to_string();
    let (code, text) = s.run(
        "B",
        &["acquire", "lane", "outer", "--bind", &ppid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    std::fs::write(t.join("go"), "").unwrap();
    // An event, not a 10 s cap (TLS-150): the outer timing lives until `p` is
    // dropped below, so the child's answer comes while it runs.
    until("the child's timed start answered", &|| {
        t.join("rc").exists()
    });
    let log = std::fs::read_to_string(t.join("child.log")).unwrap_or_default();
    let rc = std::fs::read_to_string(t.join("rc")).unwrap_or_default();
    assert_eq!(rc.trim(), "6", "the child's timed start: {log}");
    assert!(log.contains("cannot reuse"), "{log}");
    drop(p);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-135 review r11, sol⟩ A refused timing's record stays while its lock is
/// still held (here a child of the refusing `run` keeps the descriptors: the
/// REFUSE_HOLDER hook): `status` still names it, and it goes once the lock
/// is free. A record removed under a held lock hid a live timing from every
/// scan.
///
/// Mutation (2026-11-27): forget_timed removing the record without its lock
/// probe -> `timed=1` with no record (red); restored, green.
#[test]
fn cdo_slot_a_refused_timing_keeps_its_record_while_held() {
    let s = Slot::new();
    let fake_name = format!("t135r{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let _build = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let (code, text) = s.run(
        "A",
        &["run", "lane", "refused", "--timed", "--", "true"],
        &[
            ("CDO_SLOT_BUILD_NAMES", fake_name.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "0"),
            // 600 s: the test ends it itself; 30 s could pass before the
            // checks below on a loaded host (Fable, TLS-150 r1).
            ("CDO_SLOT_TEST_REFUSE_HOLDER", "600"),
        ],
    );
    assert_eq!(code, Some(6), "{text}");
    assert!(
        s.probe().ends_with("timed=1"),
        "precondition: the lock is held"
    );
    let (_, status) = s.run("B", &["status"], &[]);
    assert!(
        status.contains("timed by lane"),
        "the held timing lost its record: {status}"
    );
    let holder = std::fs::read_to_string(s.dir().join("holder.pid")).unwrap();
    std::process::Command::new("kill")
        .arg(holder.trim())
        .status()
        .unwrap();
    until("the timing ends", &|| s.probe().ends_with("timed=0"));
}

/// ⟨TLS-160⟩ While a timing drains (waits for the builds already running,
/// before its commit point), `status` says it is starting: its "since" is the
/// take, not the start of timing (TLS-160: read as a timing beside a build).
/// Once committed, the line says no more. A commit mark that is not a regular
/// file (a FIFO) is never read: `status` returns and says nothing more. A
/// stalled read of a real mark is cut at 2 s: the guard still refuses a build
/// beside the timing.
///
/// Mutations (2026-11-28): the `starting` suffix dropped from timed_describe
/// -> the draining line lacks it (red); the mark read's `timeout` dropped ->
/// the guard times out and allows (red); the regular-file check and the
/// `timeout` both dropped -> `status` blocks on the FIFO (red: either alone
/// keeps it from blocking); each restored, green.
#[test]
fn cdo_slot_status_says_a_draining_timing_is_starting() {
    let s = Slot::new();
    let fake_name = format!("t160d{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let build = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let bpid = build.0.id();
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let log = s.0.path().join("drained.log");
    let mut drained = Reap(
        s.cmd(
            "A",
            &["acquire", "lane", "drained", "--bind", &tpid, "--timed"],
            &[("CDO_SLOT_BUILD_NAMES", fake_name.as_str())],
        )
        .stdout(log_file(&log))
        .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .spawn()
        .unwrap(),
    );
    // A real drain first (sol, TLS-160 r1): the timing names the stand-in
    // build it waits for, and only then is its status judged.
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    until("the drain waits for the stand-in build", &|| {
        read().contains(&format!("waiting for build processes to end: PID {bpid} "))
    });
    let starting = "; starting: it waits for running builds to end before it times";
    let (_, status) = s.run("B", &["status"], &[]);
    assert!(status.contains(starting), "a draining timing: {status}");
    // Its commit mark is read only when it is a regular file (sol r1): a FIFO
    // there must not block `status` (the guard waits for it, times out and
    // then allows). 120 s only guards a hang here.
    let commit = std::fs::read_dir(s.dir().join("timings"))
        .unwrap()
        .flatten()
        .find_map(|e| {
            std::fs::read_to_string(e.path())
                .ok()?
                .lines()
                .find_map(|l| l.strip_prefix("commit=").map(str::to_string))
        })
        .expect("the timing's commit id");
    let mark = s.dir().join("commit").join(&commit);
    std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&mark)
            .status()
            .unwrap()
            .success()
    );
    let mut st = Reap(
        s.cmd("B", &["status"], &[])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let asked = std::time::Instant::now();
    while st.0.try_wait().unwrap().is_none() {
        assert!(
            asked.elapsed() < std::time::Duration::from_secs(120),
            "status blocked on a FIFO commit mark"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let text = piped_text(&mut st.0);
    assert!(
        text.contains("timed by lane since") && !text.contains(starting),
        "{text}"
    );
    std::fs::remove_file(&mark).unwrap();
    drop(build);
    let code = drained.0.wait().unwrap().code();
    assert_eq!(code, Some(0), "{}", read());
    let (_, status) = s.run("B", &["status"], &[]);
    assert!(status.contains("timed by lane since"), "{status}");
    assert!(
        !status.contains(starting),
        "committed, still starting: {status}"
    );
    // A stalled read of the commit mark (the test hook holds it 60 s) never
    // holds the guard past its 30 s timeout, after which it would allow: the
    // read is bounded, and the guard still refuses a build beside the timing
    // (sol, TLS-160 r2).
    let input = serde_json::json!({
        "tool_name": "Bash",
        "session_id": "B",
        "tool_input": { "command": "cargo build" },
    });
    let (code, text) = s.guard_raw_env(&input.to_string(), &[("CDO_SLOT_TEST_MARK_STALL_S", "60")]);
    assert_eq!(
        code,
        Some(2),
        "the guard beside a timing, its mark read stalled: {text}"
    );
    drop(tm);
    until("free", &|| s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-135 review r11, sol; Fable⟩ The process to time is checked again right
/// before the publication, under the gate (its start time from --bind's one
/// read), and on every round of the drain: one that ended meanwhile is
/// refused, never timed. Two windows: ended while the gate was held (its own
/// refusal line), and ended while the drain waited for a build.
///
/// Mutations (2026-11-27): the recheck after the gate's pause dropped -> the
/// drain's line instead of the gate's (red); the drain's per-round check
/// dropped -> the acquire waits for the build (no answer in 15 s, red; the
/// bound is [`HANG`] since TLS-150, below the build's 600 s); each
/// restored, green.
#[test]
fn cdo_slot_a_timed_process_that_ends_is_never_timed() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    // Ended in the gate's window.
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut gated = spawn_piped(
        &s,
        "A",
        &["acquire", "lane", "gated", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_TIMED_GATE_S", "60")],
    );
    s.wait_paused();
    drop(tm);
    s.resume();
    let (code, in_time, text) = end_within(&mut gated);
    assert!(in_time, "{text}");
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("the process to bind (PID"), "{text}");
    until("no timing", &|| s.probe() == "held=1 own=0 timed=0");

    // Ended while the drain waited for a build.
    let fake_name = format!("t135d{}", std::process::id());
    let fake = s.0.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let _build = stand_in(&s, &fake, &["-c".as_ref(), "sleep 600; true".as_ref()]);
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut drained = spawn_piped(
        &s,
        "A",
        &["acquire", "lane", "drained", "--bind", &tpid, "--timed"],
        &[
            ("CDO_SLOT_BUILD_NAMES", fake_name.as_str()),
            ("CDO_SLOT_POLL_S", "1"),
        ],
    );
    until("the timing drains", &|| s.probe().ends_with("timed=1"));
    drop(tm);
    let (code, in_time, text) = end_within(&mut drained);
    assert!(in_time, "the drain went on for a dead process: {text}");
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("the process it was to time"), "{text}");
    until("no timing", &|| s.probe() == "held=1 own=0 timed=0");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r12, sol⟩ ONE commit point for a timed start's hold and
/// timing. Its keepers take their go, then keep only once the acquire wrote
/// its commit mark: an acquire that dies before it leaves nothing held or
/// timed (each keeper reads the mark again after it saw the death); one that
/// dies after it leaves both kept, to end with the bound process; a commit
/// mark that cannot be written ends both (exit 5).
///
/// Mutations (2026-11-27): the keepers keeping without the mark (their
/// `exit 0` on no commit dropped) -> after the death before the commit the
/// slot stays held (red); the commit write's failure ignored -> exit 0 and
/// held (red); each restored, green.
#[test]
fn cdo_slot_one_commit_point_for_the_hold_and_the_timing() {
    let s = Slot::new();
    // The acquire dies before its commit.
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let mut a = s.bg(
        "B",
        &["acquire", "lane", "before", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_COMMIT_S", "60")],
    );
    s.wait_paused();
    assert_eq!(s.probe(), "held=1 own=0 timed=1", "precondition");
    a.0.kill().unwrap();
    a.0.wait().unwrap();
    until("both keepers abort", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });

    // The acquire dies after its commit.
    let mut a = s.bg(
        "B",
        &["acquire", "lane", "after", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_COMMITTED_S", "60")],
    );
    s.wait_paused();
    a.0.kill().unwrap();
    a.0.wait().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1000));
    assert_eq!(
        s.probe(),
        "held=1 own=0 timed=1",
        "the committed start was dropped"
    );
    drop(tm);
    until("they end with the process", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });

    // The commit mark cannot be written.
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "B",
        &["acquire", "lane", "failed", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_COMMIT_FAIL", "1")],
    );
    assert_eq!(code, Some(5), "{text}");
    assert!(text.contains("could not write its commit mark"), "{text}");
    until("nothing held or timed", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });
    drop(tm);
}

/// ⟨TLS-135 review r12, sol⟩ The commit point commits only what still stands:
/// the hold released, or the timing's keeper killed, in the window right
/// before the mark -> the start is refused (exit 6, saying which), and
/// nothing is left timed.
///
/// Mutation (2026-11-27): commit_standing always true -> the start reports
/// success (exit 4) for a hold that ended (red); restored, green.
#[test]
fn cdo_slot_a_commit_checks_what_it_commits() {
    let s = Slot::new();
    let tm = sleeper();
    let tpid = tm.id().to_string();
    // The hold ended in the window (by its bind: release refuses under a
    // starting timing, TLS-370).
    assert_eq!(s.run("C", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let mut a = spawn_piped(
        &s,
        "C",
        &["acquire", "lane", "released", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_COMMIT_S", "60")],
    );
    s.wait_paused();
    end_hold_by_its_keeper(&s, "C");
    s.resume();
    let (code, in_time, text) = end_within(&mut a);
    assert!(in_time, "{text}");
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("its hold ended"), "{text}");
    until("nothing timed", &|| s.probe().ends_with("timed=0"));

    // The timing's keeper killed in the window.
    assert_eq!(s.run("C", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let mut a = spawn_piped(
        &s,
        "C",
        &["acquire", "lane", "killed", "--bind", &tpid, "--timed"],
        &[("CDO_SLOT_TEST_PAUSE_COMMIT_S", "60")],
    );
    s.wait_paused();
    let k = keepers(&s, b"_keep\0timed\0");
    assert_eq!(k.len(), 1, "precondition: one timing keeper");
    std::process::Command::new("kill")
        .args(["-9", &k[0].to_string()])
        .status()
        .unwrap();
    until("its lock is free", &|| s.probe().ends_with("timed=0"));
    s.resume();
    let (code, in_time, text) = end_within(&mut a);
    assert!(in_time, "{text}");
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("its timing ended"), "{text}");
    assert_eq!(s.probe(), "held=1 own=0 timed=0");
    assert_eq!(s.run("C", &["release"], &[]).0, Some(0));
    drop(tm);
}

/// ⟨TLS-368⟩ A timed start's hold is not final before its commit: a start sharing
/// it by its token is "still starting" (6), and "already yours" (4) only after the
/// commit. A timed start that dies before its commit leaves its mark to the next
/// hold's sweep: the next start takes the slot. "Already timed" needs the timing's
/// hold standing: after that hold is released, an acquire bound to the timing's
/// process and a nested `run --timed` are refused (6), not told "already timed"; a
/// timing so left (`holdless`) still blocks an unrelated timed start.
///
/// Proof: /work/.al-sem/tools-notes/tls368/proofs.md.
#[test]
fn cdo_slot_a_timed_hold_is_final_only_at_its_commit() {
    let s = Slot::new();
    let token = ("CDO_SLOT_TOKEN", "t368");
    let share = ["acquire", "lane", "share"];
    // A token share while the timed start waits before its commit.
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let timed = ["acquire", "lane", "timed", "--bind", &tpid, "--timed"];
    let mut a = spawn_piped(
        &s,
        "B",
        &timed,
        &[token, ("CDO_SLOT_TEST_PAUSE_COMMIT_S", "60")],
    );
    s.wait_paused();
    let (code, text) = s.run("C", &share, &[token]);
    assert_eq!(code, Some(6), "shared before its commit: {text}");
    assert!(text.contains("still starting"), "{text}");
    s.resume();
    let (code, in_time, text) = end_within(&mut a);
    assert!(in_time && code == Some(0), "{code:?}: {text}");
    let (code, text) = s.run("C", &share, &[token]);
    assert_eq!(code, Some(4), "not shared after its commit: {text}");
    drop(tm);
    until("it ends with its process", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });

    // A timed start that dies before its commit: its mark does not outlive it.
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let timed = ["acquire", "lane", "timed", "--bind", &tpid, "--timed"];
    let mut a = s.bg(
        "B",
        &timed,
        &[token, ("CDO_SLOT_TEST_PAUSE_COMMIT_S", "60")],
    );
    s.wait_paused();
    let marks = || -> Vec<String> {
        std::fs::read_dir(s.dir())
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with("draining."))
            .collect()
    };
    let dead = marks();
    assert_eq!(dead.len(), 1, "precondition: the start's mark: {dead:?}");
    a.0.kill().unwrap();
    a.0.wait().unwrap();
    until("nothing held or timed", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });
    assert_eq!(marks(), dead, "precondition: the mark outlived its hold");
    let (code, text) = s.run("C", &["acquire", "lane", "next"], &[]);
    assert_eq!(code, Some(0), "{text}");
    // ⟨review r1, sol⟩ The next take swept it (its own mark went at its go).
    assert_eq!(
        marks(),
        Vec::<String>::new(),
        "the dead start's mark stayed"
    );
    assert_eq!(s.run("C", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // "Already timed" after the timing's hold ended (by its bind: TLS-370).
    assert_eq!(s.run("D", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let (code, text) = s.run("D", &timed, &[]);
    assert_eq!(
        code,
        Some(4),
        "precondition: shares its session's hold: {text}"
    );
    let (code, text) = s.run("D", &timed, &[]);
    assert_eq!(code, Some(4), "precondition: already timed: {text}");
    assert!(text.contains("already timed"), "{text}");
    end_hold_by_its_keeper(&s, "D");
    assert_eq!(s.probe(), "held=0 own=0 timed=1", "precondition");
    let (code, text) = s.run("D", &timed, &[]);
    assert_eq!(code, Some(6), "already timed with no hold: {text}");
    assert!(text.contains("has no hold standing"), "{text}");
    // Holdless is no free slot: an unrelated timed start is refused too.
    let other = sleeper();
    let opid = other.id().to_string();
    let (code, text) = s.run(
        "E",
        &["acquire", "lane", "other", "--bind", &opid, "--timed"],
        &[],
    );
    assert_ne!(
        code,
        Some(0),
        "a second timing beside a holdless one: {text}"
    );
    assert!(text.contains("a timing runs"), "{text}");
    assert!(!text.contains("timed by lane (other)"), "{text}");
    drop(tm);
    until("nothing held or timed", &|| {
        s.probe() == "held=0 own=0 timed=0"
    });

    // ⟨review r1, sol⟩ A `run --timed` taking a fresh hold: a token share before its
    // commit is "still starting"; its command (the token's holder) shares it.
    let inner = format!("'{SLOT}' acquire lane inner; echo inner=$?");
    let mut r = spawn_piped(
        &s,
        "B",
        &[
            "run", "lane", "fresh", "--timed", "--", "bash", "-c", &inner,
        ],
        &[token, ("CDO_SLOT_TEST_PAUSE_COMMIT_S", "60")],
    );
    s.wait_paused();
    let (code, text) = s.run("C", &share, &[token]);
    assert_eq!(
        code,
        Some(6),
        "a run's hold shared before its commit: {text}"
    );
    assert!(text.contains("still starting"), "{text}");
    s.resume();
    let (code, in_time, text) = end_within(&mut r);
    assert!(in_time && code == Some(0), "{code:?}: {text}");
    assert!(
        text.contains("inner=4"),
        "its command did not share it: {text}"
    );
    assert!(s.wait_free());

    // A nested `run --timed` whose timing's hold ended: refused, its command not
    // run. The hold ends by its keeper (TLS-370: release refuses under a timing).
    assert_eq!(s.run("F", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let keeper = hold_keeper(&s, "F");
    let inner = format!(
        "kill -TERM {keeper} && for i in $(seq 200); do '{SLOT}' probe | grep -q '^held=0' && break; sleep 0.1; done; '{SLOT}' run lane inner --timed -- echo ran; echo inner=$?"
    );
    let (code, text) = s.run(
        "F",
        &[
            "run", "lane", "outer", "--timed", "--", "bash", "-c", &inner,
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("inner=6"), "{text}");
    assert!(text.contains("has no hold standing"), "{text}");
    assert!(!text.contains("\nran"), "{text}");
    assert!(s.wait_free());
}

/// ⟨TLS-370⟩ `release` never ends a hold under a running timing: a start told
/// "already timed" would go on with no hold. Under the timing gate it refuses (6)
/// while a timing's id lock lives, and after the timing's process ends it releases.
/// A start passing the gate makes it refuse after its bounded wait. A timed start
/// queued at the gate behind a release refuses after it (its hold ended), its
/// command not run. A refused release (land's EXIT trap) strands nothing: the hold
/// still ends with its keeper's bind.
///
/// Proof: /work/.al-sem/tools-notes/tls370/proofs.md.
#[test]
fn cdo_slot_release_refuses_under_a_running_timing() {
    let s = Slot::new();
    // A hand hold shared by a timing: release refused, then allowed.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let timed = ["acquire", "lane", "timed", "--bind", &tpid, "--timed"];
    let (code, text) = s.run("A", &timed, &[]);
    assert_eq!(
        code,
        Some(4),
        "precondition: shares its session's hold: {text}"
    );
    let (code, text) = s.run("A", &["release"], &[]);
    assert_eq!(code, Some(6), "released under a timing: {text}");
    assert!(
        text.contains("not released: a timing runs in this hold"),
        "{text}"
    );
    assert!(
        text.contains("end the timing's process, then release"),
        "{text}"
    );
    assert_eq!(
        s.probe(),
        "held=1 own=0 timed=1",
        "the refusal changed something"
    );
    drop(tm);
    until("the timing ends", &|| s.probe().ends_with("timed=0"));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // A timed start passing the gate: release waits its bounded time, then refuses.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let timed = ["acquire", "lane", "timed", "--bind", &tpid, "--timed"];
    let mut start = spawn_piped(
        &s,
        "A",
        &timed,
        &[("CDO_SLOT_TEST_PAUSE_TIMED_GATE_S", "60")],
    );
    s.wait_paused();
    let t0 = std::time::Instant::now();
    let (code, text) = s.run("A", &["release"], &[]);
    assert_eq!(code, Some(6), "released beside a start in the gate: {text}");
    assert!(text.contains("the timing gate stayed busy"), "{text}");
    assert!(text.contains("nothing changed: try again"), "{text}");
    // It names the start in the gate, never itself.
    assert!(text.contains("acquire lane timed"), "{text}");
    assert!(!text.contains("cdo-slot release"), "{text}");
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(30),
        "an unbounded wait"
    );
    s.resume();
    let (code, in_time, text) = end_within(&mut start);
    assert!(in_time && code == Some(4), "{code:?}: {text}");
    drop(tm);
    until("the timing ends", &|| s.probe().ends_with("timed=0"));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // A timed start queued at the gate behind a release: refused after it, its
    // command not run.
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let mut release = spawn_piped(
        &s,
        "A",
        &["release"],
        &[("CDO_SLOT_TEST_PAUSE_RELEASE_S", "60")],
    );
    s.wait_paused();
    let mut queued = spawn_piped(
        &s,
        "A",
        &["run", "lane", "queued", "--timed", "--", "echo", "ran"],
        &[],
    );
    // Queued at the gate: timing_gate runs `flock -x -w ...` as a child of the run's
    // own shell, which blocks there while the release holds the gate.
    let rpid = queued.0.id().to_string();
    until("the run waits at the timing gate", &|| {
        std::fs::read_dir("/proc").unwrap().flatten().any(|e| {
            let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
            let Some((head, rest)) = stat.rsplit_once(") ") else {
                return false;
            };
            head.ends_with("(flock") && rest.split(' ').nth(1) == Some(rpid.as_str())
        })
    });
    s.resume();
    let (code, in_time, text) = end_within(&mut release);
    assert!(in_time && code == Some(0), "{code:?}: {text}");
    let (code, in_time, text) = end_within(&mut queued);
    assert!(in_time, "{text}");
    assert_eq!(code, Some(6), "{text}");
    // Past the gate, before anything is published, its hold is found gone.
    assert!(
        text.contains("--timed refused: its hold ended before its timing started; nothing taken"),
        "{text}"
    );
    assert!(!text.contains("\nran"), "{text}");
    assert!(s.wait_free());

    // land's EXIT trap releasing under a timing: refused, and the slot still frees
    // when land exits (its hold is bound to land's PID).
    let tm = sleeper();
    let tpid = tm.id().to_string();
    // As scripts/land: a hold bound to its own PID, `release` in its EXIT trap.
    let land = s.0.path().join("land-stand-in.sh");
    std::fs::write(
        &land,
        format!(
            "export CDO_SLOT_TOKEN=t370\n\
             bash '{SLOT}' acquire land landing --wait --bind $$ || exit 9\n\
             trap 'bash '\\''{SLOT}'\\'' release; echo trap=$?' EXIT\n\
             bash '{SLOT}' acquire lane timed --bind {tpid} --timed; echo timed=$?\n"
        ),
    )
    .unwrap();
    let out = s.cmd_at(&land, "L", &[], &[]).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("timed=4"),
        "precondition: the timing shares land's hold: {text}"
    );
    assert!(text.contains("not released: a timing runs"), "{text}");
    assert!(text.contains("trap=6"), "{text}");
    until("land's hold ends with land", &|| {
        s.probe().starts_with("held=0")
    });
    drop(tm);
    assert!(s.wait_free());
}

/// ⟨TLS-370⟩ A timed start's hold ends within a second of its bound process: its
/// holder's own release is refused while its timing runs, so the hold ends with the
/// bind, and its keeper polls the bind as often as the timing's (0.2 s). At the old
/// 2 s, before-after's next run met the hold and was not run (TLS-370's gate).
///
/// Mutation (2026-12-16): the hold keeper's poll back at 2 s for a timed hold ->
/// red; restored, green.
#[test]
fn cdo_slot_a_timed_hold_ends_within_a_second_of_its_bind() {
    let s = Slot::new();
    let t = sleeper();
    let tpid = t.id().to_string();
    let (code, text) = s.run(
        "",
        &["acquire", "lane", "bound", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(s.probe(), "held=1 own=0 timed=1", "precondition");
    drop(t);
    let t0 = std::time::Instant::now();
    until("the hold ends", &|| s.probe() == "held=0 own=0 timed=0");
    let took = t0.elapsed();
    assert!(
        took < std::time::Duration::from_secs(1),
        "the hold outlived its bind by {took:?}"
    );
}

/// ⟨TLS-135 review r12, sol⟩ The id locks decide whether a timing runs, not the
/// aggregate `timed.lock`: a timed `run` whose command closes its copy of
/// `timed.lock`, leaves a worker with the id lock only and exits keeps the
/// timing live (`probe` says timed=1; a foreign gate refuses after its wait;
/// a second timing is refused).
///
/// Mutation (2026-11-27): timed_now asking `timed.lock` alone -> probe says
/// timed=0 while the id lock is held (red); restored, green.
#[test]
fn cdo_slot_a_worker_with_only_the_id_lock_keeps_the_timing() {
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let body = "tl=$(readlink -f \"$CDO_SLOT_DIR/timed.lock\"); \
        for f in /proc/$$/fd/*; do [ \"$(readlink \"$f\")\" = \"$tl\" ] && eval \"exec ${f##*/}>&-\"; done; \
        sleep 600 </dev/null >/dev/null 2>&1 & exit 0";
    let (code, text) = s.run(
        "A",
        &["run", "lane", "worker", "--timed", "--", "bash", "-c", body],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        s.probe().ends_with("timed=1"),
        "the id lock alone did not keep the timing"
    );
    let out = gate_cmd(&s, &gate, &script, &[], &[("CDO_SLOT_ENTRY_WAIT_S", "1")])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "a gate beside it: {text}");
    let t2 = sleeper();
    let t2pid = t2.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "second", "--bind", &t2pid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(6), "a second timing beside it: {text}");
    drop(t2);
    // ⟨TLS-370⟩ The id lock alone is a running timing to release too.
    let (code, text) = s.run("A", &["release"], &[]);
    assert_eq!(code, Some(6), "released beside the worker's timing: {text}");
    assert!(text.contains("a timing runs in this hold"), "{text}");
    // The slot's cleanup ends the worker.
}

/// ⟨TLS-135 review r12, sol⟩ holds_lock reads each descriptor on its own: one
/// it cannot read (the FDINFO hook marks descriptor 0 so, everywhere) does not
/// hide a later one that carries the lock (the timed command's own gate runs),
/// and leaves a "no" incomplete, which is unknown (an unrelated gate refuses at
/// once, "cannot tell").
///
/// Mutations (2026-11-27): an unread descriptor ending the read at once as
/// unknown -> the timed command's own gate refuses (red); the incomplete "no"
/// taken as a plain "no" -> the unrelated gate parks and refuses after its
/// wait instead (red); each restored, green.
///
/// ⟨TLS-185⟩ The exit code goes to `ownrc.w`, then `mv` to `ownrc`: the test
/// waits for `ownrc`, so it never reads a file the shell made but has not
/// written. Proof (2026-12-01): a `sleep 2` between making and writing the
/// file -> with the old `echo $? >ownrc`, "its own gate: left: \"\"" (red,
/// the landing failure); with the rename, green.
#[test]
fn cdo_slot_an_unread_descriptor_keeps_a_match_and_makes_a_no_unknown() {
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    let body = format!(
        "CDO_SLOT_TEST_FDINFO_UNREADABLE=0 bash '{gate_script}' fmt >{td}/own.log 2>&1; \
         echo $? >{td}/ownrc.w; mv {td}/ownrc.w {td}/ownrc; {w_done}",
        w_done = wait_for(&format!("{td}/done"))
    );
    let mut run = s.bg(
        "A",
        &["run", "lane", "own", "--timed", "--", "bash", "-c", &body],
        &[("PATH", &path)],
    );
    until("the command's gate ran", &|| t.join("ownrc").exists());
    let ownrc = std::fs::read_to_string(t.join("ownrc")).unwrap_or_default();
    let own = std::fs::read_to_string(t.join("own.log")).unwrap_or_default();
    assert_eq!(ownrc.trim(), "0", "its own gate: {own}");
    let wrapped = format!("CDO_SLOT_TEST_FDINFO_UNREADABLE=0 bash '{gate_script}' fmt");
    let out = gate_shell(
        &s,
        &gate,
        &script,
        &wrapped,
        &[("CDO_SLOT_ENTRY_WAIT_S", "1")],
    )
    .output()
    .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("cannot tell"), "{text}");
    std::fs::write(t.join("done"), "").unwrap();
    run.0.wait().unwrap();
}

/// ⟨TLS-135 review r12, sol⟩ A build entry whose line has a process of our
/// user it cannot read, started after the timing's taker (it could have
/// inherited the lock: the UNREADABLE hook marks the gate's wrapper shell so),
/// cannot tell whether the running timing is its own, and refuses at once
/// ("cannot tell"), rather than taking it for foreign or own. One started
/// before the taker (here: the test process) is skipped: it cannot hold it.
///
/// Mutations (2026-11-27): `unknown` read as `none` -> the wrapper's gate
/// parks and refuses after its wait instead (red); the started-before-taker
/// skip dropped -> the gate under the unreadable test process refuses with
/// "cannot tell" instead of parking (red); each restored, green.
#[test]
fn cdo_slot_an_unreadable_line_refuses_its_entry() {
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "timing", "--bind", &tpid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(4), "{text}");
    let gate_script = gate.join(&script).display().to_string();
    let wrapped = format!("CDO_SLOT_TEST_UNREADABLE_PID=$$ bash '{gate_script}' fmt");
    let out = gate_shell(
        &s,
        &gate,
        &script,
        &wrapped,
        &[("CDO_SLOT_ENTRY_WAIT_S", "1")],
    )
    .output()
    .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("cannot tell"), "{text}");
    let me = std::process::id().to_string();
    let out = gate_cmd(
        &s,
        &gate,
        &script,
        &[],
        &[
            ("CDO_SLOT_ENTRY_WAIT_S", "1"),
            ("CDO_SLOT_TEST_UNREADABLE_PID", me.as_str()),
        ],
    )
    .output()
    .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("still r") && !text.contains("cannot tell"),
        "an older unreadable process was taken as a possible holder: {text}"
    );
    drop(tm);
    until("no timing", &|| s.probe().ends_with("timed=0"));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-135 review r9, sol⟩ A timing is live while its id lock is held,
/// whatever its PIDs: a timed `run` whose command backgrounds a worker and
/// exits leaves the worker holding the timing (it inherited the locks) after
/// the run and its command are gone. A gate then waits for it (here: refuses
/// after 1 s) and a second timing is refused; neither goes on beside it.
///
/// Mutation (2026-11-27): r8's ending rule put back (a `run`'s timing skipped
/// once its run and command are dead) -> the gate is admitted and builds
/// beside the live timing (red); restored, green.
#[test]
fn cdo_slot_a_timing_is_live_while_its_lock_is_held() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let cargo_log = || std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let (code, text) = s.run(
        "A",
        &[
            "run",
            "lane",
            "worker",
            "--timed",
            "--",
            "bash",
            "-c",
            "sleep 600 </dev/null >/dev/null 2>&1 & exit 0",
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        s.probe().ends_with("timed=1"),
        "precondition: the worker keeps the timing"
    );
    let out = gate_cmd(&s, &gate, &script, &[], &[("CDO_SLOT_ENTRY_WAIT_S", "1")])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "the gate beside the live timing: {text}"
    );
    assert_eq!(cargo_log(), "", "it built beside the live timing: {text}");
    let t2 = sleeper();
    let t2pid = t2.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "second", "--bind", &t2pid, "--timed"],
        &[],
    );
    assert_eq!(code, Some(6), "a second timing beside the live one: {text}");
    drop(t2);
    // The slot's cleanup ends the worker (its environment names the folder).
}

/// ⟨TLS-135 review r9, sol⟩ A new timing's own line is that of the process it
/// will be bound to, not of its launcher: a command under timing A that starts
/// `acquire --timed --bind PID` for a process outside A's line is refused at
/// once (that timing would be foreign to A).
///
/// Mutation (2026-11-27): the gate judging the own line from the launcher
/// (`foreign_timing` with no root) -> the acquire passes as A's own and
/// publishes a second timing (exit 4, red); restored, green.
#[test]
fn cdo_slot_a_timing_is_judged_by_the_process_it_binds() {
    let s = Slot::new();
    let t = s.0.path();
    let td = t.display().to_string();
    let other = sleeper();
    let opid = other.id();
    let body = format!(
        "bash '{SLOT}' acquire lane bound --bind {opid} --timed; echo $? >{td}/rc.w; mv {td}/rc.w {td}/rc"
    );
    let (code, text) = s.run(
        "A",
        &["run", "lane", "outer", "--timed", "--", "bash", "-c", &body],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let rc = std::fs::read_to_string(t.join("rc")).unwrap_or_default();
    assert_eq!(
        rc.trim(),
        "6",
        "a timing bound outside the line passed: {text}"
    );
    assert!(
        text.contains("refused: another timing runs in this slot"),
        "{text}"
    );
    drop(other);
}

/// ⟨TLS-135 review r9, sol⟩ A keeper that never says it started (here it
/// stops itself right after it has the timing: since r10 it inherits the
/// acquire's) is killed and reaped before the acquire goes on: a stopped one
/// kept its locks, and TERM does not wake it. The acquire drops its own copy,
/// refuses (exit 5) and nothing is left timed.
///
/// Mutation (2026-11-27): the timeout sending TERM and returning (r8) -> the
/// stopped keeper keeps the timing ("timed=1" after the refusal, red);
/// restored, green.
#[test]
fn cdo_slot_a_keeper_that_never_starts_is_ended() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "stopped", "--bind", &tpid, "--timed"],
        &[
            ("CDO_SLOT_TEST_KEEPER_STOP", "1"),
            ("CDO_SLOT_TEST_SPAWN_STEPS", "40"),
        ],
    );
    assert_eq!(code, Some(5), "{text}");
    assert!(text.contains("its keeper did not start"), "{text}");
    assert_eq!(
        s.probe(),
        "held=1 own=0 timed=0",
        "the stopped keeper kept its timing"
    );
    drop(tm);
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// The (keeper PID, child PID, bystander PID) the CDO_SLOT_TEST_KEEPER_CHILD hook
/// wrote in slot `s` (its files removed here), once both exist.
fn keeper_child(s: &Slot) -> (u32, u32, u32) {
    let (keeper, child) = keeper_file(s, "keeper-child.");
    let (k2, other) = keeper_file(s, "keeper-other.");
    assert_eq!(keeper, k2, "one keeper wrote both");
    (keeper, child, other)
}

/// The (keeper PID, PID) of the one `<prefix><keeper>` file in slot `s` (removed
/// here), once it exists.
fn keeper_file(s: &Slot, prefix: &str) -> (u32, u32) {
    let got = std::cell::Cell::new(None);
    until("the keeper's child was started", &|| {
        let Ok(d) = std::fs::read_dir(s.dir()) else {
            return false;
        };
        for e in d.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(k) = name.strip_prefix(prefix) else {
                continue;
            };
            let Ok(c) = std::fs::read_to_string(e.path()) else {
                continue;
            };
            if let (Ok(k), Ok(c)) = (k.parse(), c.trim().parse()) {
                let _ = std::fs::remove_file(e.path());
                got.set(Some((k, c)));
                return true;
            }
        }
        false
    });
    got.get().unwrap()
}

/// /proc stat's process group and session of `pid`.
fn group_and_session(pid: u32) -> (u32, u32) {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let f: Vec<&str> = stat.rsplit_once(") ").unwrap().1.split(' ').collect();
    (f[2].parse().unwrap(), f[3].parse().unwrap())
}

/// ⟨TLS-365⟩ The keeper's children go with it. The test hook
/// CDO_SLOT_TEST_KEEPER_CHILD gives a keeper a child that keeps every descriptor
/// it holds and ignores TERM, as a stalled `mv` would, in a process group of its
/// own, as `timeout` makes (checked below: its session is the keeper's, its group
/// is not). A timing keeper that never says it started, with such a child: the
/// spawner's kill ends the child too, so nothing is left timed. A hold keeper with
/// such a child: `release` TERMs, then KILLs the child it outlived, the slot is
/// free and nothing names it. Both times the hook's bystander, in the same
/// session and a group of its own but with another token, survives: the token,
/// not the session alone, decides what is ended.
///
/// Proof: /work/.al-sem/tools-notes/tls365/proofs.md.
#[test]
fn cdo_slot_a_keepers_children_end_with_it() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "stopped", "--bind", &tpid, "--timed"],
        &[
            ("CDO_SLOT_TEST_KEEPER_STOP", "1"),
            ("CDO_SLOT_TEST_SPAWN_STEPS", "40"),
            ("CDO_SLOT_TEST_KEEPER_CHILD", "600"),
        ],
    );
    assert_eq!(code, Some(5), "{text}");
    assert!(text.contains("its keeper did not start"), "{text}");
    // The child existed (so the kill had one to reach), and is gone. The
    // bystander (same session, another token) was not reached.
    let (keeper, child, other) = keeper_child(&s);
    until("the timing keeper's child ended", &|| !running(child));
    assert_eq!(
        s.probe(),
        "held=1 own=0 timed=0",
        "the stopped keeper's child kept its timing"
    );
    bystander_survived(keeper, other);
    drop(tm);
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free(), "free after the first release");

    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "with a child"],
        &[("CDO_SLOT_TEST_KEEPER_CHILD", "600")],
    );
    assert_eq!(code, Some(0), "{text}");
    let (keeper, child, other) = keeper_child(&s);
    assert!(running(child), "precondition: the hold keeper's child runs");
    let (group, session) = group_and_session(child);
    assert_eq!(session, keeper, "precondition: in the keeper's session");
    assert_ne!(group, keeper, "precondition: in a group of its own");
    let (code, text) = s.run("A", &["release"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(s.wait_free(), "the keeper's child kept the hold");
    assert!(!running(child), "the keeper's child outlived the release");
    bystander_survived(keeper, other);
    until("nothing names the slot", &|| users(&s.dir()).is_empty());
}

/// The hook's bystander `other` (in keeper `keeper`'s session, a group of its
/// own, another token) still runs after the keeper was ended; then it is ended.
fn bystander_survived(keeper: u32, other: u32) {
    assert!(running(other), "an end of the keeper killed its bystander");
    let (group, session) = group_and_session(other);
    assert_eq!(
        session, keeper,
        "precondition: the bystander shares the session"
    );
    assert_ne!(
        group, keeper,
        "precondition: the bystander has its own group"
    );
    let env = std::fs::read(format!("/proc/{other}/environ")).unwrap();
    assert!(
        env.split(|b| *b == 0)
            .any(|v| v == b"CS_ADMIT=00000000000000000000000000000000"),
        "precondition: the bystander carries another token"
    );
    // SAFETY: kill(2) on the bystander just seen running.
    unsafe { libc::kill(other as libc::pid_t, libc::SIGKILL) };
}

/// ⟨TLS-366⟩ cdo-slot signals another process only through `pidfd_kill`: its
/// code has one `kill -` line, the test hook's `kill -STOP $$` (itself; review
/// r1, sol: not even spawn_keeper's own child, which bash may have reaped
/// already); `signal_keeper` calls the helper for the keeper and each member;
/// the helper's program signals only through its pidfd (`pidfd_send_signal`,
/// never `os.kill`), the probe (signal 0) before the signal. A test cannot force
/// a PID's reuse, so "the checked process is the signalled one" rests on this
/// row plus the skew rows of [`cdo_slot_pidfd_kill_signals_only_what_it_checked`].
///
/// Proof: /work/.al-sem/tools-notes/tls366/proofs.md.
#[test]
fn cdo_slot_signals_only_through_a_pidfd() {
    let src = std::fs::read_to_string(SLOT).unwrap();
    let kills: Vec<&str> = src
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.starts_with('#')
                && l.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|w| matches!(w, "kill" | "pkill" | "killall"))
        })
        .collect();
    assert_eq!(
        kills,
        [r#"[[ -z "${CDO_SLOT_TEST_KEEPER_STOP:-}" ]] || kill -STOP $$"#],
        "a signal outside pidfd_kill"
    );
    let prog = src
        .split_once("pidfd_prog='")
        .and_then(|(_, r)| r.split_once("\n'\n"))
        .expect("pidfd_prog")
        .0;
    assert!(!prog.contains("os.kill"), "the helper signals by PID");
    assert_eq!(prog.matches("pidfd_send_signal(fd, ").count(), 2, "{prog}");
    let probe = prog.find("pidfd_send_signal(fd, 0)").expect("the probe");
    let send = prog.find("pidfd_send_signal(fd, sig)").expect("the signal");
    assert!(probe < send, "the signal before its probe: {prog}");
    let body = src
        .split_once("\nsignal_keeper() {\n")
        .and_then(|(_, r)| r.split_once("\n}\n"))
        .expect("signal_keeper")
        .0;
    assert!(
        body.contains(r#"pidfd_kill "$1" "$2" "$3""#)
            && body.contains(r#"pidfd_kill "$1" "$p" "" "$2" "$4""#),
        "{body}"
    );
}

/// ⟨TLS-366⟩ `pidfd_kill` (reached as `_pidfd_kill`) signals a process only when
/// what it read after opening its pidfd matches: the keeper's start time, or a
/// member's session and token as a whole environment entry. A read that does
/// not match, as a reused PID's would (test hook CDO_SLOT_TEST_PIDFD_SKEW=start
/// or token, on the right arguments), sends nothing. Without a pidfd (=none) it
/// sends nothing and says so, exit 3. A gone PID: nothing, exit 0. Bad
/// arguments: exit 2.
///
/// Proof: /work/.al-sem/tools-notes/tls366/proofs.md.
#[test]
fn cdo_slot_pidfd_kill_signals_only_what_it_checked() {
    let s = Slot::new();
    let kill = |args: &[&str], skew: &str| {
        let mut a = vec!["_pidfd_kill"];
        a.extend_from_slice(args);
        s.run("A", &a, &[("CDO_SLOT_TEST_PIDFD_SKEW", skew)])
    };
    let mark = format!("{OWNER_VAR}={}", owner_mark());

    // The keeper's way: by start time.
    let mut k = sleeper();
    let pid = k.id().to_string();
    let start = live_start_of(k.id()).unwrap();
    let wrong = format!("{start}0");
    assert_eq!(kill(&["TERM", &pid, &wrong], ""), (Some(0), String::new()));
    assert_eq!(
        kill(&["TERM", &pid, &start], "start"),
        (Some(0), String::new())
    );
    let (code, text) = kill(&["TERM", &pid, &start], "none");
    assert_eq!(code, Some(3), "{text}");
    assert!(text.contains("no pidfd"), "{text}");
    // Review r2, sol: /proc numbers its pidfd otherwise (another namespace).
    let (code, text) = kill(&["TERM", &pid, &start], "ns");
    assert_eq!(code, Some(3), "{text}");
    assert!(text.contains("in /proc); nothing sent"), "{text}");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(running(k.id()), "signalled on a start time it did not read");
    assert_eq!(kill(&["TERM", &pid, &start], ""), (Some(0), String::new()));
    use std::os::unix::process::ExitStatusExt;
    let st = k.wait().unwrap();
    assert_eq!(st.signal(), Some(libc::SIGTERM), "not signalled: {st:?}");
    // Gone (reaped): nothing to signal.
    assert_eq!(kill(&["TERM", &pid, &start], ""), (Some(0), String::new()));

    // A member's way: by session and token.
    let mut m = sleeper();
    let pid = m.id().to_string();
    let (_, sid) = group_and_session(m.id());
    let sid = sid.to_string();
    let other = (sid.parse::<u32>().unwrap() + 1).to_string();
    for (args, skew) in [
        (
            ["TERM", pid.as_str(), "", sid.as_str(), "CS_ADMIT=none"],
            "",
        ),
        (
            ["TERM", pid.as_str(), "", other.as_str(), mark.as_str()],
            "",
        ),
        (
            ["TERM", pid.as_str(), "", sid.as_str(), mark.as_str()],
            "token",
        ),
    ] {
        assert_eq!(kill(&args, skew), (Some(0), String::new()), "{args:?}");
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(running(m.id()), "signalled a member it did not check");
    assert_eq!(
        kill(&["TERM", &pid, "", &sid, &mark], ""),
        (Some(0), String::new())
    );
    let st = m.wait().unwrap();
    assert_eq!(st.signal(), Some(libc::SIGTERM), "not signalled: {st:?}");

    // Bad arguments: an unknown signal, no check at all, a session without a
    // token.
    let n = sleeper();
    let pid = n.id().to_string();
    let (_, nsid) = group_and_session(n.id());
    let nsid = nsid.to_string();
    assert_eq!(kill(&["HUP", &pid, "1"], "").0, Some(2));
    assert_eq!(kill(&["TERM", &pid, ""], "").0, Some(2));
    assert_eq!(kill(&["TERM", &pid, "", &nsid, ""], "").0, Some(2));
    assert!(running(n.id()));
}

/// ⟨TLS-366 review r1, sol⟩ An inherited SHELLOPTS with `monitor` does not turn
/// job control on in cdo-slot: with it, spawn_keeper's background subshell would
/// lead its own group, `exec setsid` would fork, and the spawner would watch a
/// launcher that ends at once instead of the keeper. A hold is taken and released.
///
/// Proof: /work/.al-sem/tools-notes/tls366/proofs.md.
#[test]
fn cdo_slot_job_control_stays_off() {
    let s = Slot::new();
    let monitor = [(
        "SHELLOPTS",
        "braceexpand:hashall:interactive-comments:monitor",
    )];
    let (code, text) = s.run("A", &["acquire", "lane", "monitor"], &monitor);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        s.probe().starts_with("held=1 "),
        "no hold after the acquire"
    );
    let (code, text) = s.run("A", &["release"], &monitor);
    assert_eq!(code, Some(0), "{text}");
    assert!(s.wait_free(), "the hold outlived its release");
}

/// ⟨TLS-366 review r2, sol and Opus⟩ A keeper whose start time the spawner did
/// not read (test hook CDO_SLOT_TEST_NO_CSTART, as when the child had ended and
/// been reaped by then) is still checked, by its session and token: the stopped
/// timing keeper and its child are ended, nothing else (the bystander has another
/// token), and the acquire says its keeper did not start (exit 5), never the loud
/// stop of a keeper it could not signal.
///
/// Proof: /work/.al-sem/tools-notes/tls366/proofs.md.
#[test]
fn cdo_slot_a_keeper_with_no_start_read_is_checked_by_its_token() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "stopped", "--bind", &tpid, "--timed"],
        &[
            ("CDO_SLOT_TEST_KEEPER_STOP", "1"),
            ("CDO_SLOT_TEST_SPAWN_STEPS", "40"),
            ("CDO_SLOT_TEST_KEEPER_CHILD", "600"),
            ("CDO_SLOT_TEST_NO_CSTART", "1"),
        ],
    );
    assert_eq!(code, Some(5), "{text}");
    assert!(text.contains("its keeper did not start"), "{text}");
    let (keeper, child, other) = keeper_child(&s);
    until("the keeper and its child ended", &|| {
        !running(keeper) && !running(child)
    });
    assert_eq!(
        s.probe(),
        "held=1 own=0 timed=0",
        "the stopped keeper kept its timing"
    );
    bystander_survived(keeper, other);
    drop(tm);
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
}

/// ⟨TLS-366 review r2, sol⟩ spawn_keeper waits for a keeper it signalled only once
/// it has ended, and at most 10 s. Here the helper's check fails (test hook
/// CDO_SLOT_TEST_PIDFD_SKEW=token: the token read does not match, for the keeper
/// and for each member, the keeper among them), so it sends nothing, and the
/// stopped keeper never ends: the acquire stops loudly
/// after the bound, naming it, instead of waiting for ever.
///
/// Proof: /work/.al-sem/tools-notes/tls366/proofs.md.
#[test]
fn cdo_slot_a_keeper_that_does_not_end_is_waited_for_at_most_10_s() {
    let s = Slot::new();
    assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
    let tm = sleeper();
    let tpid = tm.id().to_string();
    let t0 = std::time::Instant::now();
    let (code, text) = s.run(
        "A",
        &["acquire", "lane", "stopped", "--bind", &tpid, "--timed"],
        &[
            ("CDO_SLOT_TEST_KEEPER_STOP", "1"),
            ("CDO_SLOT_TEST_SPAWN_STEPS", "40"),
            ("CDO_SLOT_TEST_PIDFD_SKEW", "token"),
        ],
    );
    let took = t0.elapsed();
    assert_eq!(code, Some(1), "{text}");
    assert!(took.as_secs() < 60, "took {took:?}");
    let keeper = keepers(&s, b"_keep\0timed\0");
    assert_eq!(keeper.len(), 1, "{keeper:?}");
    assert!(
        text.contains(&format!(
            "a keeper ({}) that did not start still runs 10 s after its KILL",
            keeper[0]
        )),
        "{text}"
    );
    // SAFETY: kill(2) on the stopped timing keeper just found.
    unsafe { libc::kill(keeper[0], libc::SIGKILL) };
    until("the timing ended with its keeper", &|| {
        s.probe() == "held=1 own=0 timed=0"
    });
    drop(tm);
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
}

/// ⟨TLS-366, review r1 sol⟩ When the helper cannot signal (test hook
/// CDO_SLOT_TEST_PIDFD_SKEW=none: no pidfd, exit 3; =crash: an uncaught error,
/// exit 1), spawn_keeper's last failure path sends nothing (no plain kill: bash
/// may have reaped its child already), does not wait (the stopped keeper would
/// never end), and stops loudly within the bound, naming the keeper and its
/// child left running, never the bystander (another token). Both still run; they
/// are ended here, and with them the timing.
///
/// Proof: /work/.al-sem/tools-notes/tls366/proofs.md.
#[test]
fn cdo_slot_a_keeper_without_a_pidfd_ends_with_no_hang() {
    for skew in ["none", "crash"] {
        let s = Slot::new();
        assert_eq!(s.run("A", &["acquire", "lane", "by hand"], &[]).0, Some(0));
        let tm = sleeper();
        let tpid = tm.id().to_string();
        let t0 = std::time::Instant::now();
        let (code, text) = s.run(
            "A",
            &["acquire", "lane", "stopped", "--bind", &tpid, "--timed"],
            &[
                ("CDO_SLOT_TEST_KEEPER_STOP", "1"),
                ("CDO_SLOT_TEST_SPAWN_STEPS", "40"),
                ("CDO_SLOT_TEST_KEEPER_CHILD", "600"),
                ("CDO_SLOT_TEST_PIDFD_SKEW", skew),
            ],
        );
        let took = t0.elapsed();
        assert_eq!(code, Some(1), "{skew}: {text}");
        assert!(took.as_secs() < 60, "{skew}: took {took:?}");
        assert!(
            text.contains("could not be ended safely (no pidfd signal)"),
            "{skew}: {text}"
        );
        let (keeper, child, other) = keeper_child(&s);
        assert!(
            text.contains(&format!("a keeper ({keeper})")),
            "{skew}: {text}"
        );
        let list = text
            .split_once("may keep its locks:")
            .and_then(|(_, r)| r.split_once(';'))
            .map_or("", |(l, _)| l);
        let named: Vec<u32> = list
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|w| w.parse().ok())
            .collect();
        assert!(
            named.contains(&keeper) && named.contains(&child),
            "{skew}: {text}"
        );
        assert!(!named.contains(&other), "{skew}: {text}");
        assert!(running(keeper), "{skew}: the keeper was signalled");
        assert!(running(child), "{skew}: the keeper's child was signalled");
        // SAFETY: kill(2) on the hook's keeper, child and bystander, just seen
        // running (the keeper is stopped: only KILL ends it).
        unsafe {
            libc::kill(keeper as libc::pid_t, libc::SIGKILL);
            libc::kill(child as libc::pid_t, libc::SIGKILL);
            libc::kill(other as libc::pid_t, libc::SIGKILL);
        }
        until("the keeper and its child ended", &|| {
            !running(keeper) && !running(child)
        });
        until("the timing ended with them", &|| {
            s.probe() == "held=1 own=0 timed=0"
        });
        drop(tm);
        assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
        assert!(s.wait_free());
    }
}

/// ⟨TLS-135 review r9 Fable, r10 sol⟩ Under one timed `run`, a nested
/// perf-bounds owns the run's timing (it inherited the id lock file): it is
/// told "already timed" and times under that timing, taking no second one,
/// and a sibling step started meanwhile owns it too and runs (before r10 the
/// nested perf-bounds took a timing of its own, and the sibling was refused).
///
/// Mutation (2026-11-27): the open-file owner dropped from `timing_scan` ->
/// the nested perf-bounds is refused (another timing runs) and times nothing
/// (red); restored, green.
#[test]
fn cdo_slot_a_nested_timed_start_runs_under_its_runs_timing() {
    use std::os::unix::fs::PermissionsExt;
    // On the repository's filesystem: the lock key there is not `stat`'s
    // (review r12, Fable).
    let s = Slot::on_repo_fs();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let td = t.display().to_string();
    // A perf-bounds stand-in that times 5 s.
    let bin1 = perf_bounds_stand_in(&s);
    let body = std::fs::read_to_string(&bin1)
        .unwrap()
        .replace("sleep 1", "sleep 5");
    let bin = t.join("perf-bounds-5s");
    std::fs::write(&bin, body).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin_s = bin.display().to_string();
    let path = format!(
        "{}:{}",
        gate.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let gate_script = gate.join(&script).display().to_string();
    // The sibling waits for the "already timed" line or the nested perf-bounds'
    // end, bounded by HANG (300 s), not 20 s (TLS-150): past 20 s the sibling
    // started anyway and the test checked a weaker order without failing. A
    // nested perf-bounds that ends without the line (the break) fails the
    // `pb.log` assertion below.
    let inner = format!(
        "{{ bash '{gate_script}' perf-bounds >{td}/pb.log 2>&1; echo $? >{td}/pbrc; }} & \
         timeout 300 bash -c 'until grep -qs \"already timed\" {td}/pb.log || [ -e {td}/pbrc ]; do sleep 0.05; done'; \
         bash '{gate_script}' fmt >{td}/fmt.log 2>&1; echo $? >{td}/rc.w; mv {td}/rc.w {td}/rc; wait"
    );
    let out = s
        .cmd(
            "A",
            &[
                "run", "lane", "outer", "--timed", "--", "bash", "-c", &inner,
            ],
            &[
                ("PATH", &path),
                ("CI_STEPS_PERF_BOUNDS_BIN", &bin_s),
                NO_HOST_PRESSURE,
                ("CDO_SLOT_ENTRY_WAIT_S", "30"),
            ],
        )
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let fmt = std::fs::read_to_string(t.join("fmt.log")).unwrap_or_default();
    let rc = std::fs::read_to_string(t.join("rc")).unwrap_or_default();
    let pb = std::fs::read_to_string(t.join("pb.log")).unwrap_or_default();
    let pbrc = std::fs::read_to_string(t.join("pbrc")).unwrap_or_default();
    assert!(pb.contains("already timed"), "{pb} {text}");
    assert_eq!(pbrc.trim(), "0", "{pb}");
    assert!(
        pb.contains("ci-steps: perf-bounds timing:"),
        "the nested perf-bounds timed: {pb}"
    );
    assert_eq!(rc.trim(), "0", "the sibling step: {fmt} {text}");
    let second = std::fs::read_dir(s.dir().join("timings"))
        .unwrap()
        .flatten()
        .filter(|e| {
            std::fs::read_to_string(e.path()).is_ok_and(|c| c.contains("perf-bounds timing"))
        })
        .count();
    assert_eq!(second, 0, "a second timing was taken");
}

/// ⟨TLS-308⟩ A cargo build typed into a folder whose binaries the gates time or
/// cache (`<target>/gate-release`, cdo-speed's cache `al-sem/cdo-speed`) is
/// refused with the slot free; the same build elsewhere, and a line that only
/// names the folder (r1: only cargo's `--target-dir` value or a `CARGO_TARGET_DIR=`
/// assignment counts), pass. Only ci-steps and cdo-speed build there (their writers
/// cooperate).
#[test]
fn cdo_slot_guard_refuses_a_build_into_a_publishing_target() {
    let s = Slot::new();
    for c in [
        "CARGO_TARGET_DIR=target/gate-release cargo build --profile release-fast",
        "cargo build --target-dir /home/x/.cache/al-sem/cdo-speed/build/target-r1",
        "cargo build --target-dir=gate-release",
        "cd /tmp && CARGO_TARGET_DIR=\"$HOME/.cache/al-sem/cdo-speed/private-target\" cargo test",
    ] {
        let (code, text) = s.guard("B", c);
        assert_eq!(code, Some(2), "{c}: {text}");
        assert!(text.contains("TLS-308"), "{c}: {text}");
    }
    for c in [
        "cargo build",
        "CARGO_TARGET_DIR=/tmp/gate-releases cargo build",
        "ls target/gate-release",
        "cargo build && ls target/gate-release",
        "cargo build --target-dir /tmp/t && cat ~/.cache/al-sem/cdo-speed/bin/x",
    ] {
        let (code, text) = s.guard("B", c);
        assert_eq!(code, Some(0), "{c}: {text}");
    }
}

/// ⟨TLS-325⟩ A stand-in cgroup folder of a container with a `gib` GB limit.
pub(crate) fn container_of(gib: u64) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("memory.max"), format!("{}\n", gib << 30)).unwrap();
    dir
}

/// ⟨TLS-325⟩ `probe --small` adds `small=` to the decision line, and its `own` is also
/// the hold's token's. Plain `probe` (land and older guards read it) keeps its line.
#[test]
fn cdo_slot_probe_small_says_the_container_and_the_token() {
    let s = Slot::new();
    let (c17, c48) = (container_of(17), container_of(48));
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let at48 = ("CDO_GATE_CGROUP", c48.path().to_str().unwrap());
    let ask = |session: &str, args: &[&str], env: &[(&str, &str)]| {
        let (code, text) = s.run(session, args, env);
        assert_eq!(code, Some(0), "{text}");
        text.lines().next().unwrap_or_default().to_string()
    };
    let small = ["probe", "--small"];
    assert_eq!(ask("A", &small, &[at17]), "held=0 own=0 timed=0 small=1");
    let holder = sleeper();
    let pid = holder.id().to_string();
    let token = ("CDO_SLOT_TOKEN", "t325");
    let bound = ["acquire", "land", "bound", "--bind", &pid];
    assert_eq!(s.run("A", &bound, &[token]).0, Some(0));
    assert_eq!(ask("B", &["probe"], &[at17]), "held=1 own=0 timed=0");
    for (session, env, want) in [
        ("B", vec![at17], "held=1 own=0 timed=0 small=1"),
        ("B", vec![at48], "held=1 own=0 timed=0 small=0"),
        ("A", vec![at17], "held=1 own=1 timed=0 small=1"),
        ("", vec![at17], "held=1 own=0 timed=0 small=1"),
        ("", vec![at17, token], "held=1 own=1 timed=0 small=1"),
    ] {
        assert_eq!(ask(session, &small, &env), want, "{session:?} {env:?}");
    }
    assert_eq!(s.run("A", &["probe", "--big"], &[]).0, Some(2));
    assert_eq!(s.run("A", &["release"], &[token]).0, Some(0));
    assert!(s.wait_free());

    // Beside an older mem-floor (it loads, but has no `mem_small`): never "large", and
    // nothing is taken.
    let bin = link_folder(&s, &["cdo-slot", "awake-clock", "host-suspended"], None);
    let floor = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/mem-floor");
    let floor = std::fs::read_to_string(floor).unwrap();
    assert_eq!(floor.matches("\nmem_small() {").count(), 1);
    let old = floor.replace("\nmem_small() {", "\nnot_there_yet() {");
    std::fs::write(bin.join("mem-floor"), old).unwrap();
    let old = |args: &[&str]| {
        let out = s.cmd_at(&bin.join("cdo-slot"), "A", args, &[at48]);
        let out = { out }.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.code(), text)
    };
    let (code, text) = old(&small);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text, "held=0 own=0 timed=0 small=1\n");
    for args in [
        &bound[..],
        &["acquire", "lane", "hand"],
        &["run", "l", "r", "--", "true"],
    ] {
        let (code, text) = old(args);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(text.contains("no mem_small"), "{text}");
        assert_eq!(s.probe(), "held=0 own=0 timed=0");
    }
}

/// ⟨TLS-325⟩ In a small container a hold taken by hand is not shared by session: a
/// bound acquire (cdo-gate's) and a `run` are refused and say what to do, so two of
/// them never start their heavy work side by side. The holder's token still shares, and
/// a container of 24 GB or more shares by session as before.
#[test]
fn cdo_slot_small_container_shares_by_token_only() {
    let s = Slot::new();
    let (c17, c48) = (container_of(17), container_of(48));
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let at48 = ("CDO_GATE_CGROUP", c48.path().to_str().unwrap());
    let worker = sleeper();
    let pid = worker.id().to_string();
    let bound = ["acquire", "cdo-gate", "gate", "--wait", "--bind", &pid];
    let run = ["run", "lane", "cmd", "--", "echo", "ran"];
    let token = ("CDO_SLOT_TOKEN", "t325");
    assert_eq!(
        s.run("A", &["acquire", "lane", "by hand"], &[token, at17])
            .0,
        Some(0)
    );
    for args in [&bound[..], &run[..]] {
        let (code, text) = s.run("A", args, &[at17]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains("release your hold (scripts/cdo-slot release), then run this again"),
            "{text}"
        );
        assert!(!text.contains("\nran"), "{text}");
        assert_eq!(s.probe(), "held=1 own=0 timed=0", "the hold stays");
    }
    assert_eq!(s.run("A", &bound, &[at17, token]).0, Some(4), "the token");
    for (args, code) in [(&bound[..], 4), (&run[..], 0)] {
        let (got, text) = s.run("A", args, &[at48]);
        assert_eq!(got, Some(code), "{args:?}: {text}");
    }
}

/// ⟨TLS-369⟩ A scan for build processes that fails is no empty scan: the drain of a
/// small container's hold (bound, by hand, a `run`) and a timed acquire refuse (exit 6,
/// nothing held, the command not run) when the scan fails before any line, when it dies
/// after its first lines (no `end` line), and when the hold's filter fails. Without
/// the checks the first and third took the slot after the grace, beside a build.
///
/// Proof: /work/.al-sem/tools-notes/tls369/proofs.md.
#[test]
fn cdo_slot_a_failed_build_scan_refuses() {
    let s = Slot::new();
    let c17 = container_of(17);
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let build_name = format!("t369b{}", std::process::id());
    let build = s.0.path().join(&build_name);
    std::os::unix::fs::symlink("/bin/bash", &build).unwrap();
    let names = ("CDO_SLOT_BUILD_NAMES", build_name.as_str());
    let cap = ("CDO_SLOT_TIMED_WAIT_S", "2");
    let worker = sleeper();
    let pid = worker.id().to_string();
    let bound = ["acquire", "cdo-gate", "gate", "--bind", &pid];
    let hand = ["acquire", "lane", "by hand"];
    let run = ["run", "lane", "cmd", "--", "echo", "ran"];
    let timed = [
        "acquire",
        "orchestrator",
        "speed",
        "--bind",
        &pid,
        "--timed",
    ];
    let refuses = |args: &[&str], env: &[(&str, &str)], want: &str| {
        let (code, text) = s.run("A", args, env);
        assert_eq!(code, Some(6), "{args:?}: {text}");
        assert!(text.contains(want), "{args:?}: {text}");
        assert!(!text.contains("\nran"), "{text}");
        assert_eq!(
            s.probe(),
            "held=0 own=0 timed=0",
            "{args:?}: something held"
        );
    };
    // A killed producer leaves no `fail` line: the reason says the scan was cut.
    let scan = "cannot scan for build processes (the scan ended before its last line)";

    // No build runs: a failed scan must not read as "none".
    let failed = ("CDO_SLOT_TEST_SCAN_FAIL", "scan");
    for args in [&bound[..], &hand[..], &run[..]] {
        refuses(args, &[at17, names, cap, failed], scan);
    }
    refuses(&timed, &[names, cap, failed], scan);
    // The hold's filter fails: no build left to see.
    let filter = ("CDO_SLOT_TEST_SCAN_FAIL", "filter");
    for args in [&bound[..], &hand[..], &run[..]] {
        refuses(
            args,
            &[at17, names, cap, filter],
            "cannot filter the build processes",
        );
    }
    // A scan that dies after its first lines (a build seen, no `end`).
    let sleep: [&std::ffi::OsStr; 2] = ["-c".as_ref(), "sleep 600; true".as_ref()];
    let running = stand_in(&s, &build, &sleep);
    let bpid = running.id().to_string();
    // The build is in the scan before any row (review r1, sol).
    until("pgrep sees the build", &|| {
        std::process::Command::new("pgrep")
            .args(["-x", &build_name])
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l == bpid)
            })
    });
    let partial = ("CDO_SLOT_TEST_SCAN_FAIL", "partial");
    for args in [&bound[..], &hand[..], &run[..]] {
        refuses(args, &[at17, names, cap, partial], scan);
    }
    refuses(&timed, &[names, cap, partial], scan);
    // Precondition: the same starts with a whole scan see the build (and not a scan
    // failure).
    let seen = format!("build processes still running after 2 s: PID {bpid} ({build_name})");
    refuses(&hand, &[at17, names, cap], &seen);

    // ⟨review r1, sol⟩ A live process it cannot read is no gone one: the build's stat,
    // any process's argv (the build-script scan), an entry's stat (its record kept).
    let unread = |site: &str, pid: &str| format!("{site}:{pid}");
    let stat = unread("stat", &bpid);
    let hook = ("CDO_SLOT_TEST_UNREAD_PID", stat.as_str());
    // ⟨Opus r1⟩ The reason names the step that failed.
    let stat_why =
        format!("cannot scan for build processes (the stat of PID {bpid} could not be read)");
    for args in [&bound[..], &hand[..], &run[..]] {
        refuses(args, &[at17, names, cap, hook], &stat_why);
    }
    refuses(&timed, &[names, cap, hook], &stat_why);
    drop(running);
    let argv = unread("argv", &pid);
    refuses(
        &timed,
        &[names, cap, ("CDO_SLOT_TEST_UNREAD_PID", argv.as_str())],
        "cannot scan for build processes (a live process's argv could not be read)",
    );
    let entry = stand_in(
        &s,
        "bash",
        &[
            "-c".as_ref(),
            format!("{RECORD_SELF} sleep 600; true").as_ref(),
        ],
    );
    let records = || std::fs::read_dir(s.dir().join("entries")).map_or(0, |d| d.count());
    until("the entry is recorded", &|| records() == 1);
    let entry_pid = entry.id().to_string();
    let epid = unread("entry", &entry_pid);
    refuses(
        &timed,
        &[names, cap, ("CDO_SLOT_TEST_UNREAD_PID", epid.as_str())],
        "cannot scan for build processes (a recorded entry's stat could not be read)",
    );
    assert_eq!(
        records(),
        1,
        "the record of a process it could not judge went"
    );
    // Precondition: read, the entry is a build to a timing (its own PID: Opus r1).
    refuses(&timed, &[names, cap], &format!("PID {entry_pid} (entry)"));
}

/// ⟨TLS-325⟩ In a small container a bound acquire and a `run` take the slot first (the
/// guard then refuses new builds), then wait for the cargo builds already running. With
/// a floor of 0 (land's) and without `--timeout` too. A build still there at the cap:
/// exit 6, the hold given back, the command not run. Not waited for: the bound
/// process's own line, a build script or a recorded entry without a cargo (one that
/// waits on the remote gate), a hold shared by its own session, a large container.
/// ⟨TLS-352⟩ A hold taken by hand is waited for too, and a start sharing another
/// session's hold by its token waits itself (exit 6 at the cap, the hold kept).
///
/// Proof (TLS-352): /work/.al-sem/tools-notes/tls352/proofs.md.
#[test]
fn cdo_slot_small_hold_waits_for_running_builds() {
    let s = Slot::new();
    let (c17, c48) = (container_of(17), container_of(48));
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let at48 = ("CDO_GATE_CGROUP", c48.path().to_str().unwrap());
    let (build_name, script_name) = (
        format!("t325b{}", std::process::id()),
        format!("t325s{}", std::process::id()),
    );
    let [build, script] = [&build_name, &script_name].map(|name| {
        let fake = s.0.path().join(name);
        std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
        fake
    });
    let sleep: [&std::ffi::OsStr; 2] = ["-c".as_ref(), "sleep 600; true".as_ref()];
    let names = ("CDO_SLOT_BUILD_NAMES", build_name.as_str());
    let scripts = ("CDO_SLOT_BUILD_SCRIPTS", script_name.as_str());
    let cap = ("CDO_SLOT_TIMED_WAIT_S", "2");
    let worker = sleeper();
    let pid = worker.id().to_string();
    let bound = ["acquire", "cdo-gate", "gate", "--bind", &pid];
    let run = ["run", "lane", "cmd", "--", "echo", "ran"];

    // A script that waits on the gate, and its entry record: no build.
    let _script = stand_in(&s, &script, &sleep);
    let entry = stand_in(
        &s,
        "bash",
        &[
            "-c".as_ref(),
            format!("{RECORD_SELF} sleep 600; true").as_ref(),
        ],
    );
    until("the entry is recorded", &|| {
        std::fs::read_dir(s.dir().join("entries")).is_ok_and(|d| d.count() == 1)
    });
    let env = [at17, names, scripts, cap];
    assert_eq!(s.run("A", &run, &env).0, Some(0), "waited for a script");
    drop(entry);

    let running_build = stand_in(&s, &build, &sleep);
    let bpid = running_build.id().to_string();
    // ⟨TLS-352⟩ A hold taken by hand waits too: its session starts its CDO work next.
    let hand = ["acquire", "lane", "by hand"];
    for args in [&bound[..], &run[..], &hand[..]] {
        let (code, text) = s.run("A", args, &env);
        assert_eq!(code, Some(6), "{args:?}: {text}");
        let want = format!("build processes still running after 2 s: PID {bpid} ({build_name})");
        assert!(text.contains(&want), "{text}");
        assert!(!text.contains("\nran"), "{text}");
        assert_eq!(s.probe(), "held=0 own=0 timed=0", "the hold was kept");
    }
    let own = ["acquire", "cdo-gate", "gate", "--bind", &bpid];
    for (why, args, env) in [
        ("its own build", &own[..], env),
        ("a large container", &bound, [at48, names, scripts, cap]),
        (
            "by hand, a large container",
            &hand,
            [at48, names, scripts, cap],
        ),
    ] {
        let (code, text) = s.run("A", args, &env);
        assert_eq!(code, Some(0), "{why}: {text}");
        assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
        assert!(s.wait_free());
    }
    // A step of the holder's (its token, its session) does not wait again.
    let token = ("CDO_SLOT_TOKEN", "t325");
    assert_eq!(s.run("L", &bound, &[at48, token]).0, Some(0));
    let (code, text) = s.run("L", &bound, &[at17, names, cap, token]);
    assert_eq!(code, Some(4), "{text}");
    // ⟨TLS-352⟩ Another session's start sharing it by the token waits for the builds
    // itself: refused at the cap, the hold its owner's still; a `run` too, its
    // command not run.
    for args in [&bound[..], &run[..]] {
        let (code, text) = s.run("A", args, &[at17, names, cap, token]);
        assert_eq!(code, Some(6), "{args:?}: {text}");
        assert!(
            text.contains("not shared: build processes still running after 2 s"),
            "{text}"
        );
        assert!(!text.contains("\nran"), "{text}");
        assert_eq!(
            s.probe(),
            "held=1 own=0 timed=0",
            "the owner's hold was ended"
        );
    }
    assert_eq!(s.run("L", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // The build ends: the acquire goes on, with its hold.
    let log = s.0.path().join("wait.log");
    let waiting = || {
        let out = log_file(&log);
        let wait = ("CDO_SLOT_TIMED_WAIT_S", "300");
        let child = s
            .cmd("A", &bound, &[at17, names, wait])
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap();
        until("it waits for the build, holding the slot", &|| {
            std::fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("waiting for build processes to end: PID")
        });
        assert_eq!(s.probe(), "held=1 own=0 timed=0");
        Reap(child)
    };
    // Killed while it waits: its keeper ends with it.
    drop(waiting());
    assert!(s.wait_free(), "a killed acquire left its hold");
    let mut acquire = waiting();
    drop(running_build);
    assert_eq!(acquire.wait().unwrap().code(), Some(0));
    assert_eq!(s.probe(), "held=1 own=0 timed=0");
    drop(acquire);
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // The grace: a build that starts in it, after a scan that saw none, is waited for
    // (the awake clock is the test's, so the grace lasts until the test moves it).
    let clock = s.0.path().join("awake-us");
    set_awake_clock(&clock, 0);
    let text = || std::fs::read_to_string(&log).unwrap_or_default();
    let out = log_file(&log);
    let env = [
        at17,
        names,
        ("CDO_SLOT_TIMED_GRACE_S", "3"),
        ("CDO_AWAKE_TEST_CLOCK_FILE", clock.to_str().unwrap()),
    ];
    let mut graced = Reap(
        s.cmd("A", &run, &env)
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap(),
    );
    until("it naps in its grace", &|| {
        nap_of(&clock, "cdo-slot:wait_builds", 0).is_some()
    });
    let late = stand_in(&s, &build, &sleep);
    until("it waits for the late build", &|| {
        text().contains("waiting for build processes to end: PID")
    });
    drop(late);
    let secs = std::cell::Cell::new(0);
    let pid = graced.id();
    until("the run ends", &|| {
        secs.set(secs.get() + 4);
        set_awake_clock(&clock, secs.get());
        !running(pid)
    });
    assert_eq!(graced.wait().unwrap().code(), Some(0), "{}", text());
    assert!(text().contains("\nran"), "{}", text());
}

/// ⟨TLS-325⟩ The guard in a small container: under any untimed hold, this session's own
/// included, every build is refused, and the message names the holder and the gate.
/// ci-steps, check-goldens and remote-gate pass (they look at the slot themselves), and
/// so does a build `cdo-slot run` queues. A container of 24 GB or more is as before.
#[test]
fn cdo_slot_guard_small_container_refuses_builds_beside_a_hold() {
    let s = Slot::new();
    let (c17, c48) = (container_of(17), container_of(48));
    let ask = |who: &str, cmd: &str, cgroup: &tempfile::TempDir, stall: &str| {
        let input = serde_json::json!({"tool_name": "Bash", "session_id": who,
            "cwd": checkout(), "tool_input": {"command": cmd}});
        let mut env = vec![
            ("CDO_GATE_CGROUP", cgroup.path().to_str().unwrap()),
            ("CDO_SLOT_GUARD_TEST_STALL", stall),
        ];
        if stall == "read:9" {
            // The probe must answer within it, even on a loaded host.
            env.push(("CDO_SLOT_GUARD_TEST_DEADLINE_S", "5"));
        }
        s.guard_raw_env(&input.to_string(), &env)
    };
    let (code, text) = ask("B", "cargo test", &c17, "");
    assert_eq!(code, Some(0), "a free slot: {text}");
    let hand = ["acquire", "lane-a", "by hand"];
    assert_eq!(s.run("A", &hand, &[]).0, Some(0));
    for who in ["A", "B"] {
        for cmd in [
            "cargo test",
            "cd /tmp && cargo build",
            "scripts/cdo-before-after x",
        ] {
            let (code, text) = ask(who, cmd, &c17, "");
            assert_eq!(code, Some(2), "{who}: {cmd}: {text}");
            for says in [
                "held by lane-a (by hand)",
                "ALSEM_REMOTE_GATE=1 scripts/ci-steps test|task",
                "then start it again",
            ] {
                assert!(text.contains(says), "{says}: {text}");
            }
        }
        let (code, text) = ask(who, "cargo test", &c48, "");
        assert_eq!(code, Some(0), "{who}: a large container: {text}");
        for cmd in [
            "scripts/ci-steps test",
            "ALSEM_REMOTE_GATE=1 bash scripts/ci-steps task",
            "scripts/check-goldens --regen",
            "scripts/remote-gate",
            "scripts/cdo-slot run lane x -- cargo test",
            "git status",
        ] {
            let (code, text) = ask(who, cmd, &c17, "");
            assert_eq!(code, Some(0), "{who}: {cmd}: {text}");
        }
    }
    // A second gate of the holder's own session; a crash of the guard is judged the same,
    // and so is a failure it catches while it reads the command or a script (ci-steps:
    // a script it would allow).
    for (cmd, stall) in [
        ("scripts/land x", ""),
        ("cargo test", "verdict:raise"),
        ("cargo test", "parse:raise"),
        ("scripts/ci-steps test", "read:raise"),
    ] {
        let (code, text) = ask("A", cmd, &c17, stall);
        assert_eq!(code, Some(2), "{cmd} {stall}: {text}");
        let (code, text) = ask("A", cmd, &c48, stall);
        assert_eq!(code, Some(0), "{cmd} {stall}: {text}");
    }
    // A script whose read fails or runs out of time: refused, but not inside a `run`, which
    // queues behind the other session's hold. A failed parse knows of no `run`.
    let script = "scripts/ci-steps test";
    let in_run = format!("scripts/cdo-slot run lane x -- {script}");
    for (stall, why) in [
        ("read:raise", "the guard failed reading a script"),
        ("read:9", "the guard ran out of time"),
    ] {
        for who in ["A", "B"] {
            let (code, text) = ask(who, script, &c17, stall);
            assert_eq!(code, Some(2), "{who} {stall}: {text}");
            assert!(text.contains(why), "{text}");
        }
        let (code, text) = ask("B", &in_run, &c17, stall);
        assert_eq!(code, Some(0), "{stall} in a run: {text}");
    }
    let (code, text) = ask("A", &in_run, &c17, "parse:raise");
    assert_eq!(code, Some(2), "{text}");
    // A command line nobody could read is no failure of the guard.
    let (code, text) = ask("A", "eval \"$X\"", &c17, "");
    assert_eq!(code, Some(0), "{text}");

    // The mark counts for the three scripts only, and they need it.
    let root = s.0.path().join("repo");
    let script = |mark: &str| format!("#!/bin/bash\n# cdo-slot-guard: build\n{mark}cargo build\n");
    let (with, without) = (script("# cdo-slot-guard-self-check\n"), script(""));
    let guard = guard_repo(
        &root,
        &[
            ("scripts/ci-steps", &with, true),
            ("scripts/other", &with, true),
            ("scripts/sub/ci-steps", &with, true),
            ("scripts/check-goldens", &without, true),
        ],
    );
    for (name, want) in [
        ("ci-steps", 0),
        ("other", 2),
        ("sub/ci-steps", 2),
        ("check-goldens", 2),
    ] {
        let cmd = root.join("scripts").join(name);
        let input = serde_json::json!({"tool_name": "Bash", "session_id": "B", "cwd": root,
            "tool_input": {"command": cmd}});
        let env = [("CDO_GATE_CGROUP", c17.path().to_str().unwrap())];
        let (code, text) = s.guard_raw_env_at(&guard, &input.to_string(), &env);
        assert_eq!(code, Some(want), "{name}: {text}");
    }
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // Never under a timing.
    let _timing = test_timing(&s, &[]);
    until("the timing runs", &|| s.0.path().join("on").exists());
    // ⟨TLS-423⟩ But for a run that goes to GitHub first, written out in full.
    for cmd in [
        "ALSEM_REMOTE_GATE=gh scripts/ci-steps task",
        "log=x; FLOW_CARD=T-1 ALSEM_REMOTE_GATE=gh TREE_SITTER_AL_PATH=/g bash scripts/ci-steps test >$log 2>&1",
        "KRAKEN_CARD=T-1 ALSEM_REMOTE_GATE=gh scripts/ci-steps task",
    ] {
        let (code, text) = ask("B", cmd, &c17, "");
        assert_eq!(code, Some(0), "{cmd}: {text}");
    }
    for cmd in [
        "scripts/ci-steps test",
        "ALSEM_REMOTE_GATE=1 scripts/ci-steps task",
        "X=gh; ALSEM_REMOTE_GATE=$X scripts/ci-steps task",
        "ALSEM_REMOTE_GATE=gh ALSEM_REMOTE_GATE=1 scripts/ci-steps task",
        "ALSEM_REMOTE_GATE=gh ALSEM_REMOTE_GATE+=x scripts/ci-steps task",
        "ALSEM_REMOTE_GATE=gh; scripts/ci-steps task",
        "ALSEM_REMOTE_GATE=gh scripts/ci-steps all",
        "ALSEM_REMOTE_GATE=gh scripts/ci-steps task-affected",
        "ALSEM_REMOTE_GATE=gh scripts/ci-steps test --in-run",
        "ALSEM_REMOTE_GATE=gh scripts/check-goldens task",
        "ALSEM_REMOTE_GATE=gh scripts/remote-gate test",
        // Review r1: what would switch off ci-steps' own check for a timing.
        "X=y ALSEM_REMOTE_GATE=gh scripts/ci-steps task",
        "CDO_SLOT_DIR=/tmp/none ALSEM_REMOTE_GATE=gh scripts/ci-steps task",
        "export CDO_SLOT_DIR=/tmp/none; ALSEM_REMOTE_GATE=gh scripts/ci-steps task",
        "export GITHUB_ACTIONS=true RUNNER_ENVIRONMENT=github-hosted; ALSEM_REMOTE_GATE=gh scripts/ci-steps task",
        "ALSEM_REMOTE_GATE=gh scripts/ci-steps task; cargo test",
        "ALSEM_REMOTE_GATE=gh scripts/ci-steps task; scripts/ci-steps task",
    ] {
        let (code, text) = ask("B", cmd, &c17, "");
        assert_eq!(code, Some(2), "{cmd}: {text}");
        assert!(text.contains("A timing runs"), "{cmd}: {text}");
    }
}

/// ⟨TLS-423⟩ The real ci-steps and cdo-slot, beside a stand-in remote-gate that stays on
/// GitHub until told, then says that no run could start there (75). While it is on GitHub
/// a timing starts beside the run, and the run starts under a timing. When it leaves
/// GitHub it waits for the timing that runs by then before it asks the gate container.
#[test]
fn cdo_slot_a_run_on_github_and_a_timing_do_not_wait_for_each_other() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let grammar = t.join("grammar");
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    let stages = t.join("stages");
    let body = format!(
        "#!/bin/bash\necho \"$2\" >>{}\n[ \"$2\" = gh ] || exit 1\n{}\nexit 75\n",
        stages.display(),
        wait_for(&t.join("leave").display().to_string())
    );
    std::fs::write(gate.join("remote-gate"), body).unwrap();
    std::fs::set_permissions(
        gate.join("remote-gate"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let asked = || std::fs::read_to_string(&stages).unwrap_or_default();
    let log = t.join("run.log");
    let start = || {
        let env = [
            ("ALSEM_REMOTE_GATE", "gh"),
            ("TREE_SITTER_AL_PATH", grammar.to_str().unwrap()),
        ];
        Reap(
            gate_cmd(&s, &gate, &format!("{script} test"), &[], &env)
                .stdout(log_file(&log))
                .stderr(log_file(&t.join("run.err")))
                .spawn()
                .unwrap(),
        )
    };
    let counted = [
        ("CDO_SLOT_BUILD_SCRIPTS", script.as_str()),
        ("CDO_SLOT_TIMED_WAIT_S", "2"),
    ];

    let run = start();
    until("the run is on GitHub", &|| asked() == "gh\n");
    let timing = ["run", "lane", "timing", "--timed", "--", "true"];
    let (code, text) = s.run("A", &timing, &counted);
    assert_eq!(code, Some(0), "the run held up a timing: {text}");
    drop(run);

    std::fs::remove_file(&stages).unwrap();
    let mut timing = test_timing(&s, &[]);
    until("the timing runs", &|| t.join("on").exists());
    let mut run = start();
    until("the run is on GitHub under the timing", &|| {
        asked() == "gh\n"
    });
    std::fs::write(t.join("leave"), "").unwrap();
    let said = || {
        [&log, &t.join("run.err")]
            .map(|p| std::fs::read_to_string(p).unwrap_or_default())
            .concat()
    };
    until("the run waits for the timing, or goes on", &|| {
        said().contains("waiting for the CDO timing to end") || asked() != "gh\n"
    });
    assert_eq!(asked(), "gh\n", "it went on under the timing: {}", said());
    std::fs::write(t.join("end"), "").unwrap();
    assert_eq!(timing.0.wait().unwrap().code(), Some(0));
    assert_eq!(run.0.wait().unwrap().code(), Some(1), "{}", said());
    assert_eq!(asked(), "gh\nlaptop\n", "{}", said());
}

/// ⟨TLS-325 r1⟩ The guard from before TLS-325 (data/cdo-slot-guard-6638eb486, the whole
/// file, as a worktree that is not rebased still runs it) reads today's ci-steps,
/// check-goldens and remote-gate as before: beside another session's untimed hold in a
/// large container all three pass, and `ci-steps fmt` passes beside a timing.
#[test]
fn cdo_slot_guard_from_before_tls325_reads_todays_headers() {
    let s = Slot::new();
    let root = s.0.path().join("repo");
    let names = [
        "scripts/ci-steps",
        "scripts/check-goldens",
        "scripts/remote-gate",
    ];
    let today = names.map(|name| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
        (name, std::fs::read_to_string(path).unwrap())
    });
    let mut files: Vec<(&str, &str, bool)> = vec![(
        "scripts/claude-hooks/cdo-slot-guard",
        include_str!("data/cdo-slot-guard-6638eb486"),
        true,
    )];
    files.extend(
        today
            .iter()
            .map(|(name, text)| (*name, text.as_str(), true)),
    );
    let guard = guard_repo(&root, &files);
    let c48 = container_of(48);
    let ask = |cmd: &str| {
        let input = serde_json::json!({"tool_name": "Bash", "session_id": "B", "cwd": root,
            "tool_input": {"command": cmd}});
        let env = [("CDO_GATE_CGROUP", c48.path().to_str().unwrap())];
        s.guard_raw_env_at(&guard, &input.to_string(), &env)
    };
    let hand = ["acquire", "lane-a", "by hand"];
    assert_eq!(s.run("A", &hand, &[]).0, Some(0));
    for cmd in [
        "scripts/ci-steps test",
        "scripts/check-goldens",
        "scripts/remote-gate",
    ] {
        let (code, text) = ask(cmd);
        assert_eq!(code, Some(0), "{cmd}: {text}");
    }
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
    let _timing = test_timing(&s, &[]);
    until("the timing runs", &|| s.0.path().join("on").exists());
    let (code, text) = ask("scripts/ci-steps fmt");
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = ask("scripts/ci-steps test");
    assert_eq!(code, Some(2), "{text}");
}

/// ⟨TLS-325⟩ ci-steps and check-goldens start no local build beside another's untimed
/// hold in a small container: exit 69, NOT RUN, before any cargo. The hold's token
/// builds, a session that only took the hold by hand does not, and a container of 24 GB
/// or more builds as before. An answer of the slot they cannot read refuses too. In
/// `task` a step that failed first still makes the run FAILED, and a program's own 69 is
/// an ordinary failure.
#[test]
fn cdo_slot_small_hold_stops_a_local_build() {
    let s = Slot::new();
    let (gate, script) = gate_folder(&s);
    let t = s.0.path();
    let (c17, c48) = (container_of(17), container_of(48));
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let at48 = ("CDO_GATE_CGROUP", c48.path().to_str().unwrap());
    let grammar = t.join("grammar");
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    let grammar = ("TREE_SITTER_AL_PATH", grammar.to_str().unwrap());
    // (exit, text, whether a cargo got past fmt's check)
    let run = |words: &str, env: &[(&str, &str)]| {
        let env = [&[grammar], env].concat();
        let out = gate_cmd(&s, &gate, words, &[], &env).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        let log = std::fs::read_to_string(t.join("cargo-log")).unwrap_or_default();
        let _ = std::fs::remove_file(t.join("cargo-log"));
        (out.status.code(), text, log.lines().count())
    };
    let clippy = format!("{script} clippy-dev");
    let task = format!("{script} task");
    let (code, text, builds) = run(&clippy, &[at17]);
    assert!(code == Some(0) && builds > 0, "a free slot: {text}");
    let (code, text, _) = run(&script, &[at17, ("TLS325_FAIL", "fmt:69")]);
    assert_eq!(code, Some(1), "a program's own 69: {text}");
    assert!(
        text.contains("ci-steps: FAILED (1 of 1 step: fmt)"),
        "{text}"
    );

    let token = ("CDO_SLOT_TOKEN", "t325");
    let hand = s.run("B", &["acquire", "lane-b", "by hand"], &[token]);
    assert_eq!(hand.0, Some(0));
    let why = "not started: the CDO slot is held by lane-b (by hand)";
    let not_run = "ci-steps: NOT RUN (stopped during 'clippy-dev': the CDO slot allowed no local build, see above)\n";
    for (words, says) in [
        (clippy.as_str(), not_run),
        ("check-goldens --regen", ""),
        ("check-goldens ", ""),
    ] {
        for session in ["", "B"] {
            let session = ("CLAUDE_CODE_SESSION_ID", session);
            let (code, text, builds) = run(words, &[at17, session]);
            assert_eq!((code, builds), (Some(69), 0), "{words}: {text}");
            assert!(text.contains(why) && text.contains(says), "{text}");
        }
        for env in [[at48, ("TLS325", "")], [at17, token]] {
            let (code, text, builds) = run(words, &env);
            assert!(code == Some(0) && builds > 0, "{words} {env:?}: {text}");
        }
    }

    let (code, text, builds) = run(&task, &[at17]);
    assert_eq!((code, builds), (Some(69), 1), "it went on: {text}");
    assert!(text.contains(not_run), "{text}");
    let (code, text, _) = run(&task, &[at17, ("TLS325_FAIL", "fmt:1")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("ci-steps: FAILED (1 of 1 step: fmt)"),
        "{text}"
    );

    // A cdo-slot without `probe --small` (an older one), and one that answers garbage.
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
    let slot = gate.join("cdo-slot");
    for answer in ["echo usage >&2; exit 2", "echo held=0 own=0 timed=0"] {
        std::fs::remove_file(&slot).unwrap();
        std::fs::write(
            &slot,
            format!("#!/bin/bash\nif [ \"$1\" = probe ]; then {answer}; exit; fi\nexec bash '{SLOT}' \"$@\"\n"),
        )
        .unwrap();
        let (code, text, builds) = run(&clippy, &[at48]);
        assert_eq!((code, builds), (Some(69), 0), "{answer}: {text}");
        assert!(text.contains("gave no answer it can read"), "{text}");
    }
}

/// ⟨TLS-325⟩ A build whose child waits for this slot never ends while the hold waits for
/// the build: the acquire is refused as a timing's is (TLS-289), long before its cap,
/// and gives the hold back.
#[test]
fn cdo_slot_small_hold_refuses_a_build_that_waits_for_it() {
    let s = Slot::new();
    let t = s.0.path();
    let c17 = container_of(17);
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let body = format!(
        "CLAUDE_CODE_SESSION_ID=B CDO_SLOT_POLL_S=1 bash '{SLOT}' acquire queued second --wait \
         >/dev/null 2>&1; echo $? >'{}/rc'; sleep 600; true",
        t.display(),
    );
    let (build, name) = cycle_build(&s, "h", &body);
    let worker = sleeper();
    let pid = worker.id().to_string();
    let out = log_file(&t.join("hold.log"));
    let mut hold = Reap(
        s.cmd(
            "A",
            &["acquire", "land", "first", "--bind", &pid],
            &[
                at17,
                ("CDO_SLOT_BUILD_NAMES", &name),
                ("CDO_SLOT_TIMED_WAIT_S", "300"),
            ],
        )
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap(),
    );
    until("held", &|| s.probe() == "held=1 own=0 timed=0");
    std::fs::write(t.join("go"), "").unwrap();
    let code = hold.wait().unwrap().code();
    let text = std::fs::read_to_string(t.join("hold.log")).unwrap_or_default();
    assert_eq!(code, Some(6), "{text}");
    let want = format!(
        "build processes and this hold wait on each other: PID {} ({name})",
        build.id()
    );
    assert!(text.contains(&want), "{text}");
    until("the queued waiter gets the slot", &|| {
        std::fs::read_to_string(t.join("rc")).is_ok_and(|r| r == "0\n")
    });
}

/// ⟨TLS-352⟩ A hold that waits for builds is not final: a second acquire of the same
/// session is never told "already yours" from it. Without --wait it is refused (6,
/// "still starting"); with --wait it waits, reading the hold afresh. When the first
/// acquire is killed during its wait (its keeper ends with it), the second takes the
/// slot itself, waits for the build in turn, and holds it (exit 0, not 4). Once that
/// hold is final, a third acquire of the session is "already yours" at once.
///
/// Proof: /work/.al-sem/tools-notes/tls352/proofs.md.
#[test]
fn cdo_slot_a_hand_hold_is_shared_only_once_final() {
    let s = Slot::new();
    let t = s.0.path();
    let c17 = container_of(17);
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let build_name = format!("t352b{}", std::process::id());
    let build = t.join(&build_name);
    std::os::unix::fs::symlink("/bin/bash", &build).unwrap();
    let sleep: [&std::ffi::OsStr; 2] = ["-c".as_ref(), "sleep 600; true".as_ref()];
    let env = [
        at17,
        ("CDO_SLOT_BUILD_NAMES", build_name.as_str()),
        ("CDO_SLOT_TIMED_WAIT_S", "300"),
        ("CDO_SLOT_POLL_S", "1"),
    ];
    let running_build = stand_in(&s, &build, &sleep);
    let hand = ["acquire", "lane", "first"];
    let spawn = |args: &[&str], log: &str| {
        let out = log_file(&t.join(log));
        Reap(
            s.cmd("A", args, &env)
                .stdout(out.try_clone().unwrap())
                .stderr(out)
                .spawn()
                .unwrap(),
        )
    };
    let text = |log: &str| std::fs::read_to_string(t.join(log)).unwrap_or_default();
    let first = spawn(&hand, "first.log");
    until("the first waits for the build, holding the slot", &|| {
        text("first.log").contains("waiting for build processes to end: PID")
    });
    assert_eq!(s.probe(), "held=1 own=0 timed=0");

    // Without --wait: refused, not "already yours".
    let (code, out) = s.run("A", &["acquire", "lane", "second"], &env);
    assert_eq!(code, Some(6), "{out}");
    assert!(out.contains("yours, but still starting"), "{out}");

    // With --wait: it waits while the first does.
    let mut second = spawn(&["acquire", "lane", "second", "--wait"], "second.log");
    until("the second waits for the first", &|| {
        text("second.log").contains("still starting")
    });
    assert!(
        running(second.id()),
        "the second answered early: {}",
        text("second.log")
    );
    // The first is killed while it waits: its hold goes, and the second takes its own.
    drop(first);
    until("the second waits for the build itself", &|| {
        text("second.log").contains("waiting for build processes to end: PID")
    });
    assert!(running(second.id()), "{}", text("second.log"));
    drop(running_build);
    assert_eq!(
        second.wait().unwrap().code(),
        Some(0),
        "{}",
        text("second.log")
    );
    assert!(
        !text("second.log").contains("already yours"),
        "{}",
        text("second.log")
    );
    assert_eq!(s.probe(), "held=1 own=0 timed=0");
    // Final: shared at once.
    let (code, out) = s.run("A", &["acquire", "lane", "third"], &env);
    assert_eq!(code, Some(4), "{out}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // Its wait over but its go not yet taken (held before the go): still not final.
    let out = log_file(&t.join("paused.log"));
    let mut paused = Reap(
        s.cmd(
            "A",
            &hand,
            &[at17, env[1], ("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "60")],
        )
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap(),
    );
    s.wait_paused();
    let (code, out) = s.run("A", &["acquire", "lane", "second"], &env);
    s.resume();
    assert_eq!(code, Some(6), "shared before its go: {out}");
    assert!(out.contains("yours, but still starting"), "{out}");
    assert_eq!(
        paused.wait().unwrap().code(),
        Some(0),
        "{}",
        text("paused.log")
    );
    let (code, out) = s.run("A", &["acquire", "lane", "third"], &env);
    assert_eq!(code, Some(4), "{out}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // Shared by another session's token: the hold ends while the share waits for a
    // build, so the fresh read after the wait refuses (never 4 from the old read).
    let token = ("CDO_SLOT_TOKEN", "t352");
    let c48 = container_of(48);
    let at48 = ("CDO_GATE_CGROUP", c48.path().to_str().unwrap());
    assert_eq!(
        s.run("L", &["acquire", "lane", "owner"], &[at48, token]).0,
        Some(0)
    );
    let late_build = stand_in(&s, &build, &sleep);
    let out = log_file(&t.join("share.log"));
    let mut share = Reap(
        s.cmd(
            "A",
            &["acquire", "lane", "share"],
            &[env[0], env[1], env[2], env[3], token],
        )
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap(),
    );
    until("the share waits for the build", &|| {
        text("share.log").contains("waiting for build processes to end: PID")
    });
    assert_eq!(s.run("L", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
    drop(late_build);
    assert_eq!(
        share.wait().unwrap().code(),
        Some(6),
        "{}",
        text("share.log")
    );
    assert!(
        text("share.log").contains("not shared: the hold it shared ended or changed"),
        "{}",
        text("share.log")
    );
    assert_eq!(s.probe(), "held=0 own=0 timed=0");
}

/// ⟨TLS-352 review r2⟩ The windows round 2 found, each forced with a pause hook:
/// - after the keeper took its go but before the acquire removed the mark: a share is
///   refused (the mark goes only from the acquire, after a probe of the hold);
/// - a keeper that ends just after its go: the acquire exits 1, nothing held, no mark
///   and no keeper left;
/// - a reader paused after it read a marked hold that then dies, its mark swept by the
///   next take: the reader is refused, never told "already yours" (the id probed again);
/// - `run`'s mark goes after its wait, so a start under it (its token) is "already
///   yours"; and a `run` sharing another session's hold that ends during its wait is
///   refused, its command not run.
///
/// Proof: /work/.al-sem/tools-notes/tls352/proofs.md.
#[test]
fn cdo_slot_a_marked_hold_is_shared_only_once_final_and_held() {
    let s = Slot::new();
    let t = s.0.path();
    let (c17, c48) = (container_of(17), container_of(48));
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let at48 = ("CDO_GATE_CGROUP", c48.path().to_str().unwrap());
    let build_name = format!("t352f{}", std::process::id());
    let build = t.join(&build_name);
    std::os::unix::fs::symlink("/bin/bash", &build).unwrap();
    let names = ("CDO_SLOT_BUILD_NAMES", build_name.as_str());
    let hand = ["acquire", "lane", "first"];
    let share = ["acquire", "lane", "share"];
    let text = |log: &str| std::fs::read_to_string(t.join(log)).unwrap_or_default();
    let bg = |who: &str, args: &[&str], env: &[(&str, &str)], log: &str| {
        let out = log_file(&t.join(log));
        Reap(
            s.cmd(who, args, env)
                .stdout(out.try_clone().unwrap())
                .stderr(out)
                .spawn()
                .unwrap(),
        )
    };
    let marks = || {
        std::fs::read_dir(s.dir())
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("draining."))
                    .count()
            })
            .unwrap_or(0)
    };

    // After the go, before the mark goes.
    let mut first = bg(
        "A",
        &hand,
        &[at17, names, ("CDO_SLOT_TEST_PAUSE_FINAL_S", "60")],
        "final.log",
    );
    s.wait_paused();
    let (code, out) = s.run("A", &share, &[at17, names]);
    s.resume();
    assert_eq!(code, Some(6), "shared before the mark went: {out}");
    assert!(out.contains("yours, but still starting"), "{out}");
    assert_eq!(
        first.wait().unwrap().code(),
        Some(0),
        "{}",
        text("final.log")
    );
    assert_eq!(s.run("A", &share, &[at17, names]).0, Some(4));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // A keeper that ends just after its go.
    let (code, out) = s.run(
        "A",
        &hand,
        &[at17, names, ("CDO_SLOT_TEST_KEEPER_EXIT_AFTER_GO", "1")],
    );
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("ended just after its go; nothing is held"),
        "{out}"
    );
    assert!(s.wait_free(), "a hold was left");
    assert_eq!(s.probe(), "held=0 own=0 timed=0");
    assert_eq!(marks(), 0, "a mark was left");

    // A reader of a marked hold that dies, its mark swept by the next take.
    let holder = bg(
        "A",
        &hand,
        &[at17, names, ("CDO_SLOT_TEST_PAUSE_HOLDGO_S", "60")],
        "holder.log",
    );
    s.wait_paused();
    assert_eq!(marks(), 1, "precondition: the hold is marked");
    let mut reader = bg(
        "A",
        &share,
        &[at17, names, ("CDO_SLOT_TEST_PAUSE_S", "60")],
        "reader.log",
    );
    s.wait_paused();
    drop(holder);
    assert!(s.wait_free(), "the killed acquire left its hold");
    assert_eq!(s.run("B", &["acquire", "lane", "next"], &[at48]).0, Some(0));
    assert_eq!(marks(), 0, "precondition: the next take swept the mark");
    s.resume();
    assert_eq!(
        reader.wait().unwrap().code(),
        Some(6),
        "shared a dead hold: {}",
        text("reader.log")
    );
    assert_eq!(s.run("B", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());

    // `run`'s mark goes after its wait: a start under it is "already yours".
    let inner = format!("bash '{SLOT}' acquire lane inner");
    let (code, out) = s.run(
        "A",
        &["run", "lane", "outer", "--", "bash", "-c", &inner],
        &[at17, names],
    );
    assert_eq!(code, Some(4), "{out}");
    assert!(out.contains("already yours"), "{out}");
    assert!(s.wait_free());

    // A `run` sharing another session's hold that ends while it waits for a build.
    let token = ("CDO_SLOT_TOKEN", "t352r");
    assert_eq!(
        s.run("L", &["acquire", "lane", "owner"], &[at48, token]).0,
        Some(0)
    );
    let sleep: [&std::ffi::OsStr; 2] = ["-c".as_ref(), "sleep 600; true".as_ref()];
    let running_build = stand_in(&s, &build, &sleep);
    let mut run = bg(
        "A",
        &["run", "lane", "cmd", "--", "echo", "ran"],
        &[at17, names, ("CDO_SLOT_TIMED_WAIT_S", "300"), token],
        "run.log",
    );
    until("the run waits for the build", &|| {
        text("run.log").contains("waiting for build processes to end: PID")
    });
    assert_eq!(s.run("L", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
    drop(running_build);
    assert_eq!(run.wait().unwrap().code(), Some(6), "{}", text("run.log"));
    assert!(
        text("run.log").contains("not shared: the hold it shared ended or changed"),
        "{}",
        text("run.log")
    );
    assert!(!text("run.log").contains("\nran"), "{}", text("run.log"));
}

/// ⟨TLS-352⟩ As cdo_slot_small_hold_refuses_a_build_that_waits_for_it, for a hold
/// taken by hand: its wait covers the session's own cargo too, so one whose child
/// waits on this slot is refused at once (the TLS-289 cycle), not at the cap.
///
/// Proof: /work/.al-sem/tools-notes/tls352/proofs.md.
#[test]
fn cdo_slot_small_hand_hold_refuses_a_build_that_waits_for_it() {
    let s = Slot::new();
    let t = s.0.path();
    let c17 = container_of(17);
    let at17 = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    let body = format!(
        "CLAUDE_CODE_SESSION_ID=B CDO_SLOT_POLL_S=1 bash '{SLOT}' acquire queued second --wait \
         >/dev/null 2>&1; echo $? >'{}/rc'; sleep 600; true",
        t.display(),
    );
    let (build, name) = cycle_build(&s, "j", &body);
    let out = log_file(&t.join("hold.log"));
    let mut hold = Reap(
        s.cmd(
            "A",
            &["acquire", "lane", "first"],
            &[
                at17,
                ("CDO_SLOT_BUILD_NAMES", &name),
                ("CDO_SLOT_TIMED_WAIT_S", "300"),
            ],
        )
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap(),
    );
    until("held", &|| s.probe() == "held=1 own=0 timed=0");
    std::fs::write(t.join("go"), "").unwrap();
    let code = hold.wait().unwrap().code();
    let text = std::fs::read_to_string(t.join("hold.log")).unwrap_or_default();
    assert_eq!(code, Some(6), "{text}");
    let want = format!(
        "build processes and this hold wait on each other: PID {} ({name})",
        build.id()
    );
    assert!(text.contains(&want), "{text}");
    until("the queued waiter gets the slot", &|| {
        std::fs::read_to_string(t.join("rc")).is_ok_and(|r| r == "0\n")
    });
}

// --- ⟨TLS-344⟩ Which copy of the guard judges.

const HOOK: &str = "scripts/claude-hooks/cdo-slot-guard";

/// An older guard: today's with TLS-325's small-container rule turned off (it still has
/// TLS-344's copy check, so it hands over).
fn older_guard() -> String {
    let today = std::fs::read_to_string(guard_path()).unwrap();
    let rule = "    if small and held and not timed and not h.in_run and (";
    assert_eq!(today.matches(rule).count(), 1, "the rule to turn off");
    today.replacen(
        rule,
        "    if False and small and held and not timed and not h.in_run and (",
        1,
    )
}

/// `<t>/main`: a repository whose first commit holds the guard `older`, its second
/// today's, with origin/master at the second; and `<t>/lane`, a worktree of it at the
/// first. (main, lane).
fn guard_copies(s: &Slot, older: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let (main, lane) = (s.0.path().join("main"), s.0.path().join("lane"));
    guard_repo(&main, &[(HOOK, older, true)]);
    std::fs::copy(guard_path(), main.join(HOOK)).unwrap();
    repo_git(&main, &["commit", "-qam", "master"]);
    repo_git(&main, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    repo_git(
        &main,
        &["worktree", "add", "-q", lane.to_str().unwrap(), "HEAD~1"],
    );
    (main, lane)
}

/// The guard of the checkout at `root`, for a Bash call `command` from `who` there, in
/// the container `cg`, with `env`.
fn ask_copy(
    s: &Slot,
    root: &std::path::Path,
    who: &str,
    command: &str,
    cg: &tempfile::TempDir,
    env: &[(&str, &str)],
) -> (Option<i32>, String) {
    let input = serde_json::json!({"tool_name": "Bash", "session_id": who, "cwd": root,
        "tool_input": {"command": command}});
    let mut all = vec![("CDO_GATE_CGROUP", cg.path().to_str().unwrap())];
    all.extend_from_slice(env);
    s.guard_raw_env_at(&root.join(HOOK), &input.to_string(), &all)
}

/// A message without its ticking parts (the hold's age in minutes).
fn calm(text: &str) -> String {
    let parts: Vec<&str> = text
        .split(" min)")
        .map(|p| p.rsplit_once(" (").map_or(p, |x| x.0))
        .collect();
    parts.join(" min)")
}

/// CLOCK_MONOTONIC `ago` seconds back, as the guard's CDO_SLOT_GUARD_HANDOFF_AT holds it.
fn monotonic(ago: i64) -> String {
    // SAFETY: an all-zero timespec is valid; then a valid clock id and a live pointer.
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) },
        0
    );
    format!("{}.{:09}", t.tv_sec as i64 - ago, t.tv_nsec)
}

/// ⟨TLS-344⟩ A stale copy (an older origin/master version, without TLS-325's rule) whose
/// main checkout holds origin/master's copy hands the call over: beside another
/// session's hold in a small container its `cargo test` is refused with exactly the
/// message master's copy gives when run itself, and nothing is logged as a copy refusal.
/// So it does with GIT_DIR/GIT_WORK_TREE naming an empty repository (git's children
/// never see them), and reached through symlinks from a folder outside any repository
/// (the check reads the real file's folder), and with a replace object showing master's
/// tip as the lane's commit (never read). A git warning on one call (`ls-tree`) is the
/// error kind, and a FIFO at the main checkout's copy is refused in time, never read
/// blocking. The same copy with no origin/master to
/// compare with judges itself and allows it (the handover, not the copy, refused it).
#[test]
fn cdo_slot_guard_stale_copy_hands_over() {
    let s = Slot::new();
    let (main, lane) = guard_copies(&s, &older_guard());
    let c17 = container_of(17);
    assert_eq!(
        s.run("A", &["acquire", "lane-a", "by hand"], &[]).0,
        Some(0)
    );
    let (code, master) = ask_copy(&s, &main, "B", "cargo test", &c17, &[]);
    assert_eq!(code, Some(2), "{master}");
    assert!(master.contains("This container is small"), "{master}");
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!((code, calm(&text)), (Some(2), calm(&master)));
    let empty = s.0.path().join("empty");
    repo_git(s.0.path(), &["init", "-q", "-b", "master", "empty"]);
    let outside = [
        ("GIT_DIR", empty.join(".git")),
        ("GIT_WORK_TREE", empty.clone()),
    ];
    let outside: Vec<(&str, &str)> = outside
        .iter()
        .map(|(k, v)| (*k, v.to_str().unwrap()))
        .collect();
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &outside);
    assert_eq!((code, calm(&text)), (Some(2), calm(&master)), "GIT_DIR");
    let link = s.0.path().join("link");
    std::fs::create_dir_all(link.join("scripts/claude-hooks")).unwrap();
    for f in [HOOK, "scripts/cdo-slot", "scripts/mem-floor"] {
        std::os::unix::fs::symlink(lane.join(f), link.join(f)).unwrap();
    }
    let (code, text) = ask_copy(&s, &link, "B", "cargo test", &c17, &[]);
    assert_eq!((code, calm(&text)), (Some(2), calm(&master)), "symlinked");
    // A replace object showing master's tip as the first commit (the lane's) is not read.
    let tip = repo_git(&main, &["rev-parse", "HEAD"]);
    let first = repo_git(&main, &["rev-parse", "HEAD~1"]);
    repo_git(&main, &["replace", tip.trim(), first.trim()]);
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!((code, calm(&text)), (Some(2), calm(&master)), "replaced");
    let log = std::fs::read_to_string(s.dir().join("guard-refusals.log")).unwrap();
    assert!(!log.contains("copy"), "{log}");
    // A git warning on any of the check's calls (here only `ls-tree`) is the error kind.
    let path = std::env::var("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path)
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let bin = s.0.path().join("warn");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("git"),
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" ls-tree \"*) echo 'warning: x' >&2;; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let warn = format!("{}:{path}", bin.display());
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[("PATH", &warn)]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("of unknown standing") && text.contains("warning: x"),
        "{text}"
    );
    // A FIFO at the main checkout's copy: refused in time, never a blocked read.
    std::fs::remove_file(main.join(HOOK)).unwrap();
    let fifo = scrubbed(std::process::Command::new("mkfifo"))
        .arg(main.join(HOOK))
        .status()
        .unwrap();
    assert!(fifo.success());
    let began = std::time::Instant::now();
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("not a regular file"), "{text}");
    assert!(began.elapsed().as_secs() < 10, "{:?}", began.elapsed());
    repo_git(&main, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!(code, Some(0), "no master, the older copy alone: {text}");
}

/// ⟨TLS-344⟩ A copy handed the call (CDO_SLOT_GUARD_HANDOFF) that is still not
/// origin/master's never hands over again (and one that finds no origin/master is an
/// error, never "no master"), and neither can a stale copy whose main
/// checkout is old too. Both refuse a hazard under another's hold in a large container
/// (where master allows `cargo test`), logged `stale-copy`, and say how to fix it. No
/// lockout: a line with no hazard passes (`ls`, `cdo-slot status`, the fixing merge, a
/// script read and found harmless, the holder's own `cdo-slot release` in a small
/// container). Slot free: decide's verdict, so `cargo test` passes and a build into
/// `gate-release` is refused (TLS-308); a marker 12 s old, or one in the future, leaves
/// no time: refused.
#[test]
fn cdo_slot_guard_stale_copy_never_allows_more() {
    let s = Slot::new();
    let older = older_guard();
    let (main, lane) = guard_copies(&s, &older);
    let (c17, c48) = (container_of(17), container_of(48));
    // As a stale copy hands over: the marker and its start (the guard trusts a start
    // within its bound only, so each call takes a fresh one).
    let handed = |at: &str| -> (Option<i32>, String) {
        let env = [
            ("CDO_SLOT_GUARD_HANDOFF", "0123abc"),
            ("CDO_SLOT_GUARD_HANDOFF_AT", at),
        ];
        ask_copy(&s, &lane, "B", "cargo test", &c48, &env)
    };
    assert_eq!(
        s.run("A", &["acquire", "lane-a", "by hand"], &[]).0,
        Some(0)
    );
    let (code, text) = handed(&monotonic(0));
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("never a second handover"), "{text}");
    // Handed the call, it finds no origin/master: an error, never "no master".
    repo_git(&main, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let (code, text) = handed(&monotonic(0));
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("the copy that handed the call over saw it"),
        "{text}"
    );
    repo_git(&main, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    std::fs::write(main.join(HOOK), &older).unwrap();
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    let fix = format!("git -C {} merge --ff-only origin/master", main.display());
    assert!(
        text.contains("not all origin/master's either") && text.contains(&fix),
        "{text}"
    );
    let log = std::fs::read_to_string(s.dir().join("guard-refusals.log")).unwrap();
    assert_eq!(log.matches("reason=stale-copy").count(), 2, "{log}");
    std::fs::write(lane.join("ok.sh"), "echo hi\n").unwrap();
    for (who, cmd, cg) in [
        ("B", "ls", &c48),
        ("B", "scripts/cdo-slot status", &c48),
        ("B", fix.as_str(), &c48),
        ("B", "bash ok.sh", &c48),
        ("A", "scripts/cdo-slot release", &c17),
    ] {
        let (code, text) = ask_copy(&s, &lane, who, cmd, cg, &[]);
        assert_eq!(code, Some(0), "{who} {cmd}: {text}");
    }
    assert_eq!(ask_copy(&s, &lane, "A", "cargo test", &c17, &[]).0, Some(2));
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
    assert!(s.wait_free());
    assert_eq!(handed(&monotonic(0)).0, Some(0));
    for stale_marker in [monotonic(12), "1e12".to_string()] {
        let (code, text) = handed(&stale_marker);
        assert_eq!(code, Some(2), "marker {stale_marker}: {text}");
        assert!(text.contains("no time was left"), "{text}");
    }
    assert_eq!(ask_copy(&s, &lane, "B", "cargo test", &c48, &[]).0, Some(0));
    let publish = format!(
        "cargo build --target-dir {}/gate-release",
        s.0.path().display()
    );
    let (code, text) = ask_copy(&s, &lane, "B", &publish, &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("TLS-308"), "{text}");
}

/// ⟨TLS-344⟩ A copy on no origin/master commit (a task branch's) judges itself and
/// leaves one line per call in guard-copies.log (copy, blob, cwd). Under another's hold
/// in a large container it refuses `cargo test`, which master's copy allows there,
/// logged `unknown-copy`; a line with no hazard passes. guard-refusals.log holds only
/// the refusal.
#[test]
fn cdo_slot_guard_copy_being_worked_on() {
    let s = Slot::new();
    let (main, lane) = guard_copies(&s, &older_guard());
    let c48 = container_of(48);
    let mine = format!("{}# a task branch's change\n", older_guard());
    std::fs::write(lane.join(HOOK), &mine).unwrap();
    std::fs::create_dir_all(s.dir()).unwrap(); // the log's folder, before any slot call
    let blob = repo_git(&lane, &["hash-object", "--no-filters", HOOK]);
    assert_eq!(ask_copy(&s, &lane, "B", "git status", &c48, &[]).0, Some(0));
    assert_eq!(
        s.run("A", &["acquire", "lane-a", "by hand"], &[]).0,
        Some(0)
    );
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("being worked on"), "{text}");
    assert_eq!(ask_copy(&s, &main, "B", "cargo test", &c48, &[]).0, Some(0));
    assert_eq!(ask_copy(&s, &lane, "B", "echo hi", &c48, &[]).0, Some(0));
    let copies = std::fs::read_to_string(s.dir().join("guard-copies.log")).unwrap();
    let line = format!(
        " copy={:?} blob={} cwd={:?} kind=unknown",
        lane.join(HOOK).display().to_string(),
        blob.trim(),
        lane.display().to_string()
    );
    assert_eq!(copies.lines().count(), 3, "{copies}");
    assert!(
        copies.lines().all(|l| l.ends_with(&line)),
        "{copies}\nwant: {line}"
    );
    let log = std::fs::read_to_string(s.dir().join("guard-refusals.log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("hazard=build reason=unknown-copy"), "{log}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-344⟩ Master's own copy with a git that hangs, or answers past the 1 s limit,
/// decides as with a working git: slot free, `cargo test` and `ls` pass and a build into
/// `gate-release` is refused; beside another's hold in a small container `cargo test` is
/// refused with the same message. Where the error kind does change the verdict (another's
/// hold in a large container, where master allows `cargo test`), both git stubs really
/// take the error path: refused as `of unknown standing`, git timed out. A stale copy with
/// the hung git is the error kind too: slot free, it keeps decide's verdict (`cargo test`
/// passes, `gate-release` refused); beside another's hold it refuses more.
#[test]
fn cdo_slot_guard_hung_git_allows_nothing_more() {
    use std::os::unix::fs::PermissionsExt;
    let s = Slot::new();
    let (_, lane) = guard_copies(&s, &older_guard());
    let (c17, c48) = (container_of(17), container_of(48));
    let path = std::env::var("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path)
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let mut paths = vec![path.clone()];
    for (name, body) in [
        ("hang", "exec sleep 30".to_string()),
        (
            "slow",
            format!("sleep 1.5\nexec '{}' \"$@\"", real.display()),
        ),
    ] {
        let bin = s.0.path().join(name);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("git"), format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        paths.push(format!("{}:{path}", bin.display()));
    }
    let master = checkout();
    let publish = format!(
        "cargo build --target-dir {}/gate-release",
        s.0.path().display()
    );
    let free = [("cargo test", 0), ("ls", 0), (publish.as_str(), 2)];
    for p in &paths {
        for (cmd, want) in free {
            let (code, text) = ask_copy(&s, master, "B", cmd, &c48, &[("PATH", p)]);
            assert_eq!(code, Some(want), "{p} {cmd}: {text}");
        }
    }
    let hang = [("PATH", paths[1].as_str())];
    for (cmd, want) in free {
        assert_eq!(
            ask_copy(&s, &lane, "B", cmd, &c48, &hang).0,
            Some(want),
            "{cmd}"
        );
    }
    assert_eq!(
        s.run("A", &["acquire", "lane-a", "by hand"], &[]).0,
        Some(0)
    );
    let (_, want) = ask_copy(&s, master, "B", "cargo test", &c17, &[]);
    assert!(want.contains("This container is small"), "{want}");
    for p in &paths[1..] {
        let (code, text) = ask_copy(&s, master, "B", "cargo test", &c17, &[("PATH", p)]);
        assert_eq!((code, calm(&text)), (Some(2), calm(&want)), "{p}");
    }
    assert_eq!(
        ask_copy(&s, master, "B", "cargo test", &c48, &[]).0,
        Some(0)
    );
    for p in &paths[1..] {
        for root in [master, lane.as_path()] {
            let (code, text) = ask_copy(&s, root, "B", "cargo test", &c48, &[("PATH", p)]);
            assert_eq!(code, Some(2), "{p} {}: {text}", root.display());
            assert!(
                text.contains("of unknown standing") && text.contains("TimeoutExpired"),
                "{p}: {text}"
            );
        }
    }
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-344⟩ History and repository shapes. A version made by a merge (on origin/master
/// only through the merge's own diff, `-m`) is stale and hands over (allowed beside
/// another's hold in a large container, as master; a copy taken for one being worked on
/// would refuse). A plain clone's main checkout is the clone itself: an old one cannot
/// hand over. A bare main repository has no main checkout. A shallow clone is the error
/// kind; in a sha256 repository master's own copy is "same". A garbage origin/master ref
/// is broken, not missing: the error kind. A broken worktree link is
/// the error kind, not "no repository".
#[test]
fn cdo_slot_guard_copy_history_shapes() {
    let s = Slot::new();
    let older = older_guard();
    let today = std::fs::read_to_string(guard_path()).unwrap();
    let (main, lane) = guard_copies(&s, &older);
    let c48 = container_of(48);
    let merged = format!("{older}# merged\n");
    repo_git(&main, &["checkout", "-q", "-b", "side", "HEAD~1"]);
    std::fs::write(main.join(HOOK), format!("{older}# side\n")).unwrap();
    repo_git(&main, &["commit", "-qam", "side"]);
    repo_git(&main, &["checkout", "-q", "-"]);
    repo_git(&main, &["merge", "-q", "--no-commit", "-s", "ours", "side"]);
    std::fs::write(main.join(HOOK), &merged).unwrap();
    repo_git(&main, &["commit", "-qam", "merge"]);
    std::fs::write(main.join(HOOK), &today).unwrap();
    repo_git(&main, &["commit", "-qam", "today"]);
    repo_git(&main, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    std::fs::write(lane.join(HOOK), &merged).unwrap();
    assert_eq!(
        s.run("A", &["acquire", "lane-a", "by hand"], &[]).0,
        Some(0)
    );
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(0), "a merge's version hands over: {text}");

    let clone = s.0.path().join("clone");
    repo_git(&main, &["clone", "-q", ".", clone.to_str().unwrap()]);
    repo_git(&clone, &["checkout", "-q", "HEAD~3"]); // the first commit: the older guard
    let (code, text) = ask_copy(&s, &clone, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    let fix = format!("git -C {} merge --ff-only", clone.display());
    assert!(
        text.contains("an older origin/master version") && text.contains(&fix),
        "{text}"
    );

    let (bare, wt) = (s.0.path().join("bare.git"), s.0.path().join("bare-lane"));
    repo_git(
        &main,
        &["clone", "-q", "--bare", ".", bare.to_str().unwrap()],
    );
    repo_git(&bare, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    repo_git(
        &bare,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "HEAD~3"],
    );
    let (code, text) = ask_copy(&s, &wt, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("the main repository is bare"), "{text}");

    // A shallow clone (history cut short) is the error kind, never "being worked on".
    let shallow = s.0.path().join("shallow");
    let url = format!("file://{}", main.display());
    repo_git(
        s.0.path(),
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &url,
            shallow.to_str().unwrap(),
        ],
    );
    std::fs::write(shallow.join(HOOK), &older).unwrap();
    let (code, text) = ask_copy(&s, &shallow, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("of unknown standing"), "{text}");

    // A sha256 repository: master's own copy is "same" (allowed here, as master).
    let s256 = s.0.path().join("s256");
    for f in [HOOK, "scripts/cdo-slot", "scripts/mem-floor"] {
        std::fs::create_dir_all(s256.join(f).parent().unwrap()).unwrap();
        std::fs::copy(checkout().join(f), s256.join(f)).unwrap();
    }
    repo_git(
        &s256,
        &["init", "-q", "-b", "master", "--object-format=sha256"],
    );
    repo_git(&s256, &["add", "-A", "."]);
    repo_git(&s256, &["commit", "-qm", "x"]);
    repo_git(&s256, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    let (code, text) = ask_copy(&s, &s256, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(0), "sha256, master's copy: {text}");

    // A garbage loose ref for origin/master is broken, not missing: the error kind.
    std::fs::write(main.join(".git/refs/remotes/origin/master"), "garbage\n").unwrap();
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("of unknown standing") && text.contains("show-ref"),
        "{text}"
    );

    // A broken worktree link: the error kind. The guard's own words, not git's: git
    // 2.53 says "not a git repository", others "gitfile does not point to a valid
    // repository" (GitHub's runner, 2026-12-14).
    std::fs::remove_dir_all(main.join(".git/worktrees/lane")).unwrap();
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c48, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("of unknown standing") && text.contains("a broken worktree link"),
        "{text}"
    );
    // The same with GitHub's wording, from a git whose rev-parse says it: still the
    // error kind, never "no repository" (the lane's .git file is above).
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let fake = s.0.path().join("fake-git");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::write(
        fake.join("git"),
        format!(
            "#!/bin/sh\ncase \"$1\" in rev-parse) echo \"fatal: gitfile does not point to a \
             valid repository: $PWD/.git\" >&2; exit 128;; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        fake.join("git"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let path = std::env::join_paths(
        std::iter::once(fake.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let (code, text) = ask_copy(
        &s,
        &lane,
        "B",
        "cargo test",
        &c48,
        &[("PATH", path.to_str().unwrap())],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("of unknown standing")
            && text.contains("does not point to a valid repository")
            && text.contains("a broken worktree link"),
        "{text}"
    );
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

/// ⟨TLS-344, Fable r1⟩ The check covers the files beside the guard that decide too. A
/// lane whose guard is master's but whose mem-floor is older (a 16 GiB small-container
/// line, so 17 GiB reads as large) hands over: beside another session's hold in a 17 GiB
/// container its `cargo test` is refused as master refuses it. With the main checkout's
/// mem-floor old too it cannot hand over: the error kind, refused, under the asker's own
/// untimed hold too (a mem-floor known not to be master's never proves the container
/// large). With no origin/master
/// the lane alone allows it (the old mem-floor is what would have allowed it).
#[test]
fn cdo_slot_guard_checks_the_files_beside_it() {
    let s = Slot::new();
    let today = std::fs::read_to_string(checkout().join("scripts/mem-floor")).unwrap();
    let line = "((max < 24 * 1024))";
    assert_eq!(today.matches(line).count(), 1, "the line to change");
    let older = today.replacen(line, "((max < 16 * 1024))", 1);
    let (main, lane) = (s.0.path().join("main"), s.0.path().join("lane"));
    guard_repo(&main, &[("scripts/mem-floor", older.as_str(), true)]);
    std::fs::write(main.join("scripts/mem-floor"), &today).unwrap();
    repo_git(&main, &["commit", "-qam", "master"]);
    repo_git(&main, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    let lane_s = lane.to_str().unwrap();
    repo_git(&main, &["worktree", "add", "-q", lane_s, "HEAD~1"]);
    let c17 = container_of(17);
    assert_eq!(
        s.run("A", &["acquire", "lane-a", "by hand"], &[]).0,
        Some(0)
    );
    let (code, master) = ask_copy(&s, &main, "B", "cargo test", &c17, &[]);
    assert_eq!(code, Some(2), "{master}");
    assert!(master.contains("This container is small"), "{master}");
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!((code, calm(&text)), (Some(2), calm(&master)));
    std::fs::write(main.join("scripts/mem-floor"), &older).unwrap();
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("of unknown standing") && text.contains("mem-floor beside it"),
        "{text}"
    );
    // Its own untimed hold: the old mem-floor's "large" is not trusted, so small.
    let (code, text) = ask_copy(&s, &lane, "A", "cargo test", &c17, &[]);
    assert_eq!(code, Some(2), "own hold: {text}");
    assert!(text.contains("mem-floor beside it"), "{text}");
    repo_git(&main, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let (code, text) = ask_copy(&s, &lane, "B", "cargo test", &c17, &[]);
    assert_eq!(code, Some(0), "no master, the old mem-floor alone: {text}");
    assert_eq!(s.run("A", &["release"], &[]).0, Some(0));
}

// ---- ⟨TLS-349⟩ the copy check ---------------------------------------------

/// ⟨TLS-349⟩ The files one file of the set names beside itself. Bash:
/// `$(dirname "$0")/<f>`, `$(dirname "$self")/<f>` and `$(dirname "${BASH_SOURCE[0]}")/<f>`
/// (sourced, run or read), and `"$v/<f>"` after `v=$(dirname "$0")` (or `$self`,
/// `${BASH_SOURCE[0]}`). Python: `import <m>` or `from <m> import` where
/// `scripts/<m>.py` exists, `os.path.join(...__file__..., "<f>")` and
/// `os.path.join(<repo>, "scripts", "<f>")`. Comment lines aside.
fn names_reached(text: &str, python: bool, scripts: &std::path::Path) -> Vec<String> {
    let here = r#"\$\(dirname "(?:\$0|\$self|\$\{BASH_SOURCE\[0\]\})"\)"#;
    let bash = regex::Regex::new(&format!(r#"{here}/([A-Za-z0-9_.-]+)"#)).unwrap();
    // A folder variable set to the script's own folder (`here=$(dirname "$0")`).
    let var = regex::Regex::new(&format!(
        r#"(?m)^\s*(?:local\s+)?([A-Za-z_][A-Za-z0-9_]*)=(?:"{here}"|{here})\s*(?:#.*)?$"#
    ))
    .unwrap();
    let import = regex::Regex::new(r"^\s*(?:import|from)\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let joined = regex::Regex::new(r#"__file__[)\s]*,\s*"([^"]+)""#).unwrap();
    let in_scripts = regex::Regex::new(r#""scripts",\s*"([^"]+)""#).unwrap();
    let vars: Vec<regex::Regex> = var
        .captures_iter(text)
        .map(|c| {
            let v = regex::escape(&c[1]);
            regex::Regex::new(&format!(r#"\$(?:{v}\b|\{{{v}\}})/([A-Za-z0-9_.-]+)"#)).unwrap()
        })
        .collect();
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        if python {
            if let Some(c) = import.captures(line) {
                let module = format!("{}.py", &c[1]);
                if scripts.join(&module).is_file() {
                    out.push(module);
                }
            }
            out.extend(joined.captures_iter(line).map(|c| c[1].to_string()));
            out.extend(in_scripts.captures_iter(line).map(|c| c[1].to_string()));
        } else {
            out.extend(bash.captures_iter(line).map(|c| c[1].to_string()));
            for v in &vars {
                out.extend(v.captures_iter(line).map(|c| c[1].to_string()));
            }
        }
    }
    out
}

/// ⟨TLS-349⟩ The compared set is exactly what cdo-slot reaches: from cdo-slot, every
/// file a file of the set names beside itself ([`names_reached`]), to the end of the
/// chain, equals `SLOT_FILES`. A file cdo-slot starts using without joining the set
/// would run unchecked on the shared slot; a dead entry would hand over for nothing.
///
/// Proofs: see /work/.al-sem/tools-notes/tls349/proofs-v2.md (cdo-speed dropped from
/// SLOT_FILES -> red; a dead entry added -> red; a sibling named through a folder
/// variable, and one through `os.path.join(repo, "scripts", ...)`, each -> red).
#[test]
fn cdo_slot_compared_set_covers_every_file_it_reaches() {
    // Named by a set file in a part cdo-slot never runs, so not followed: (file, why).
    const NOT_REACHED: [(&str, &str); 1] = [(
        "remote-gate",
        "cdo-speed's GateHold (the speed run's laptop hold); cdo-slot runs only `cdo-speed --timed-host`, which returns before it",
    )];
    let scripts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let mut reached = std::collections::BTreeSet::from(["cdo-slot".to_string()]);
    let mut skipped = std::collections::BTreeSet::new();
    let mut todo = vec!["cdo-slot".to_string()];
    while let Some(f) = todo.pop() {
        let text = std::fs::read_to_string(scripts.join(&f))
            .unwrap_or_else(|e| panic!("scripts/{f}, reached from cdo-slot, cannot be read: {e}"));
        let python =
            f.ends_with(".py") || text.lines().next().is_some_and(|l| l.contains("python"));
        for n in names_reached(&text, python, &scripts) {
            if NOT_REACHED.iter().any(|(s, _)| *s == n) {
                skipped.insert(n);
            } else if reached.insert(n.clone()) {
                todo.push(n);
            }
        }
    }
    let listed_skips = NOT_REACHED.iter().map(|(s, _)| s.to_string()).collect();
    assert_eq!(
        skipped, listed_skips,
        "a NOT_REACHED entry no set file names"
    );
    let listed: std::collections::BTreeSet<String> = slot_files().into_iter().collect();
    assert_eq!(
        listed, reached,
        "cdo-slot's SLOT_FILES (left) against the files it reaches (right)"
    );
}

/// The byte offset of `needle` in `text` (`what` names the file), asserting it occurs
/// exactly once.
fn once(text: &str, needle: &str, what: &str) -> usize {
    assert_eq!(
        text.matches(needle).count(),
        1,
        "{what}: {needle:?} not exactly once"
    );
    text.find(needle).unwrap()
}

/// ⟨TLS-349⟩ Why the drift test's NOT_REACHED holds: cdo-slot runs only `cdo-speed
/// --timed-host`, and that branch returns before cdo-speed's one GateHold is made,
/// and remote-gate is named only inside class GateHold.
///
/// Proof: see /work/.al-sem/tools-notes/tls349/proofs-v2.md (the --timed-host return
/// moved after the GateHold -> red).
#[test]
fn cdo_slot_timed_host_returns_before_gate_hold() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/cdo-speed");
    let text = std::fs::read_to_string(path).unwrap();
    let w = "scripts/cdo-speed";
    let start = once(&text, "    if args.timed_host:\n", w);
    let ret = once(&text, "        return 0 if is_open else 3\n", w);
    let made = once(&text, "GateHold(", w);
    assert!(
        start < ret && ret < made,
        "--timed-host must return before GateHold( is made"
    );
    let block = &text[start..ret];
    assert!(
        !block.contains("GateHold") && !block.contains("remote-gate"),
        "{block}"
    );
    let class = once(&text, "\nclass GateHold:\n", w);
    let named = once(&text, "\"scripts\", \"remote-gate\"", w);
    let rest = &text[class + 1..];
    let end = [rest.find("\nclass "), rest.find("\ndef ")]
        .into_iter()
        .flatten()
        .min()
        .map_or(text.len(), |e| class + 1 + e);
    assert!(
        class < named && named < end,
        "remote-gate named outside class GateHold"
    );
}

/// ⟨TLS-349⟩ The seam only adds a real folder: cdo-slot's check tests the fixed
/// /work/.al-sem/cdo-slot first, once, and the CDO_SLOT_TEST_REAL_DIR branch after it.
///
/// Proof: see /work/.al-sem/tools-notes/tls349/proofs-v2.md (the fixed-folder term
/// deleted -> red).
#[test]
fn cdo_slot_check_tests_the_fixed_real_folder_before_the_seam() {
    let w = "scripts/cdo-slot";
    let text = std::fs::read_to_string(SLOT).unwrap();
    let fixed = once(&text, "slot_same \"$dir\" /work/.al-sem/cdo-slot", w);
    let seam = once(&text, "slot_same \"$dir\" \"$CDO_SLOT_TEST_REAL_DIR\"", w);
    assert!(
        fixed < seam,
        "the seam branch comes before the fixed folder's test"
    );
}

/// ⟨TLS-349⟩ The line the test copy of cdo-slot carries after its check: each run that
/// got past it appends its own path to `$TLS349_MARK`.
const CHECK_END: &str = "\nunset CDO_SLOT_HANDED\n";

/// ⟨TLS-349⟩ A main checkout holding the set (its cdo-slot marked after the check, see
/// [`CHECK_END`]), one commit, origin/master at it, the designation naming it; a lane
/// worktree of it; the slot folder made, empty, and named the real one
/// (`CDO_SLOT_TEST_REAL_DIR`).
struct Copies {
    s: Slot,
    root: std::path::PathBuf,
    main: std::path::PathBuf,
    lane: std::path::PathBuf,
    /// The slot folder's entries as the last [`Copies::run`] started.
    before: std::cell::RefCell<Option<std::collections::BTreeSet<String>>>,
}

/// Every path under `dir`, relative to it, folders included; `None` when `dir` is
/// no folder.
fn slot_tree(dir: &std::path::Path) -> Option<std::collections::BTreeSet<String>> {
    fn walk(
        d: &std::path::Path,
        top: &std::path::Path,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            out.insert(p.strip_prefix(top).unwrap().display().to_string());
            if e.file_type().unwrap().is_dir() {
                walk(&p, top, out);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    dir.is_dir().then(|| {
        walk(dir, dir, &mut out);
        out
    })
}

/// (exit, stdout + stderr, the copies that got past the check).
type CheckRun = (Option<i32>, String, Vec<String>);

impl Copies {
    fn new() -> Copies {
        let s = Slot::new();
        let root = std::fs::canonicalize(s.0.path()).unwrap();
        let (main, lane) = (root.join("main"), root.join("lane"));
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
        std::fs::create_dir_all(main.join("scripts")).unwrap();
        for f in slot_files() {
            let to = main.join("scripts").join(&f);
            std::fs::copy(src.join(&f), &to).unwrap();
            if f == "cdo-slot" {
                let text = std::fs::read_to_string(&to).unwrap();
                assert_eq!(text.matches(CHECK_END).count(), 1, "the check's end moved");
                let mark = "[[ -z \"${TLS349_MARK:-}\" ]] || echo \"$self\" >>\"$TLS349_MARK\"\n";
                std::fs::write(&to, text.replace(CHECK_END, &format!("{CHECK_END}{mark}")))
                    .unwrap();
            }
        }
        repo_git(&main, &["init", "-q", "-b", "master"]);
        repo_git(&main, &["add", "scripts"]);
        repo_git(&main, &["commit", "-qm", "the set"]);
        repo_git(&main, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
        let c = Copies {
            s,
            root,
            main,
            lane,
            before: Default::default(),
        };
        c.designate(Some(&format!("main={}\n", c.main.display())));
        let lane_s = c.lane.to_str().unwrap();
        repo_git(
            &c.main,
            &["worktree", "add", "-q", "--detach", lane_s, "HEAD"],
        );
        std::fs::create_dir(c.s.dir()).unwrap();
        c
    }
    /// Writes the designation file (`Some`) or removes it (`None`).
    fn designate(&self, text: Option<&str>) {
        let p = self.main.join(".git/alsem-designated");
        match text {
            Some(t) => std::fs::write(&p, t).unwrap(),
            None => std::fs::remove_file(&p).unwrap(),
        }
    }
    fn mark(&self) -> std::path::PathBuf {
        self.root.join("mark")
    }
    /// The cdo-slot of `checkout`.
    fn copy_of(&self, checkout: &std::path::Path) -> String {
        checkout.join("scripts/cdo-slot").display().to_string()
    }
    /// Appends a line to `checkout`'s `scripts/<f>`.
    fn edit(&self, checkout: &std::path::Path, f: &str) {
        let p = checkout.join("scripts").join(f);
        let mut text = std::fs::read(&p).unwrap();
        text.extend_from_slice(b"\n# edited\n");
        std::fs::write(&p, text).unwrap();
    }
    /// A `cdo-slot <args>` command from `checkout`'s copy on the real folder, as
    /// session `session`, then `env`.
    fn cmd(
        &self,
        checkout: &std::path::Path,
        session: &str,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> std::process::Command {
        let mut cmd = self
            .s
            .cmd_at(&checkout.join("scripts/cdo-slot"), session, args, &[]);
        cmd.env("CDO_SLOT_TEST_REAL_DIR", self.s.dir())
            .env("TLS349_MARK", self.mark());
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }
    /// The copies the mark file names, in order.
    fn marks(&self) -> Vec<String> {
        std::fs::read_to_string(self.mark())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
    /// `cdo-slot <args>` from `checkout`'s copy on the real folder as session A, then
    /// `env`, run to its end (the mark file emptied first).
    fn run(&self, checkout: &std::path::Path, args: &[&str], env: &[(&str, &str)]) -> CheckRun {
        let _ = std::fs::remove_file(self.mark());
        *self.before.borrow_mut() = slot_tree(&self.s.dir());
        let out = self.cmd(checkout, "A", args, env).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text, self.marks())
    }
    /// The last run made nothing: the slot folder (or its absence) has the entries it
    /// had as the run started, no ticket or entry added, and the slot is free.
    fn assert_untouched(&self) {
        let now = slot_tree(&self.s.dir());
        assert_eq!(*self.before.borrow(), now, "the slot folder was written");
        if now.is_some() {
            assert_eq!(self.s.probe(), "held=0 own=0 timed=0");
        }
    }
    /// A refusal: exit 6, one line with `words`, no copy got past the check, nothing made.
    fn assert_refused(&self, got: &CheckRun, words: &[&str]) {
        let (code, text, marks) = got;
        assert_eq!(*code, Some(6), "{text}");
        assert!(
            text.contains("cdo-slot: refused: ") && text.contains("nothing was taken"),
            "{text}"
        );
        for w in words {
            assert!(text.contains(w), "{w:?} missing: {text}");
        }
        assert!(marks.is_empty(), "a copy ran: {marks:?}");
        self.assert_untouched();
    }
    /// The copy of `ran` got past the check, and only it (exit 2: `x` is no command).
    fn assert_ran(&self, got: &CheckRun, ran: &std::path::Path) {
        let (code, text, marks) = got;
        assert_eq!(*code, Some(2), "{text}");
        assert_eq!(marks.as_slice(), [self.copy_of(ran)], "{text}");
        assert!(!text.contains("cdo-slot: refused:"), "{text}");
        self.assert_untouched();
    }
    /// acquire, run and enter from `checkout`, each refused with `words`, nothing made
    /// ([`Copies::assert_refused`]).
    fn assert_all_refused(&self, checkout: &std::path::Path, env: &[(&str, &str)], words: &[&str]) {
        for args in SLOT_COMMANDS {
            let got = self.run(checkout, args, env);
            assert!(!got.1.contains("usage"), "{args:?}: {}", got.1);
            self.assert_refused(&got, words);
        }
    }
    /// A real acquire from `checkout` takes the slot through `ran`'s copy (the acquire
    /// and its keeper both past the check as it, no other copy), and session A's
    /// release frees it again.
    fn assert_takes(&self, checkout: &std::path::Path, ran: &std::path::Path) -> String {
        let (code, text, marks) = self.run(checkout, SLOT_COMMANDS[0], &[]);
        assert_eq!(code, Some(0), "{text}");
        let want = self.copy_of(ran);
        assert_eq!(
            marks,
            [want.clone(), want],
            "the acquire and its keeper: {text}"
        );
        assert_eq!(self.s.probe(), "held=1 own=0 timed=0", "{text}");
        let (code, out, _) = self.run(checkout, &["release"], &[]);
        assert_eq!(code, Some(0), "{out}");
        until("free", &|| self.s.probe() == "held=0 own=0 timed=0");
        text
    }
}

/// ⟨TLS-349⟩ The commands the check stands in front of, spelled so each would take the
/// slot (or enter it) once past it.
const SLOT_COMMANDS: [&[&str]; 3] = [
    &["acquire", "tls349", "check"],
    &["run", "tls349", "check", "--", "true"],
    &["enter", "tls349"],
];

/// ⟨TLS-349⟩ A lane copy whose set equals origin/master's takes the slot itself; one
/// whose cdo-speed differs takes it through main's copy instead (main current, its
/// keeper main's too), saying which file differed.
#[test]
fn check_runs_an_equal_copy_and_hands_a_differing_one_to_main() {
    let c = Copies::new();
    let text = c.assert_takes(&c.lane, &c.lane);
    assert!(!text.contains("running main's"), "{text}");
    c.edit(&c.lane, "cdo-speed");
    let text = c.assert_takes(&c.lane, &c.main);
    assert!(
        text.contains("scripts/cdo-speed here differ") && text.contains("running main's cdo-slot"),
        "{text}"
    );
}

/// ⟨TLS-370 review r1, sol⟩ release is a guard now (it refuses under a timing), so it
/// is checked too: a lane copy that differs releases through main's copy; with main
/// differing too it refuses, the hold untouched (main's own copy then releases it).
#[test]
fn check_covers_release() {
    let c = Copies::new();
    let (code, text, _) = c.run(&c.lane, SLOT_COMMANDS[0], &[]);
    assert_eq!(code, Some(0), "{text}");
    c.edit(&c.lane, "cdo-speed");
    let (code, text, marks) = c.run(&c.lane, &["release"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("running main's cdo-slot"), "{text}");
    assert_eq!(marks, [c.copy_of(&c.main)], "{text}");
    until("free", &|| c.s.probe() == "held=0 own=0 timed=0");

    let (code, text, _) = c.run(&c.main, SLOT_COMMANDS[0], &[]);
    assert_eq!(code, Some(0), "{text}");
    c.edit(&c.main, "mem-floor");
    repo_git(&c.main, &["commit", "-qam", "ahead"]);
    let (code, text, marks) = c.run(&c.lane, &["release"], &[]);
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("cdo-slot: refused: "), "{text}");
    assert!(marks.is_empty(), "a copy ran: {marks:?}");
    assert_eq!(
        c.s.probe(),
        "held=1 own=0 timed=0",
        "the refusal changed the hold"
    );
    let (code, text, _) = c.run(&c.main, &["release"], &[]);
    assert_eq!(code, Some(0), "{text}");
    until("free", &|| c.s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-349⟩ Lane and main both differ from origin/master: refused, naming both sides'
/// files, nothing made. Main itself, a commit ahead of origin/master and clean, runs:
/// it is held to its own HEAD.
#[test]
fn check_refuses_when_lane_and_main_differ() {
    let c = Copies::new();
    c.edit(&c.lane, "cdo-speed");
    c.edit(&c.main, "mem-floor");
    repo_git(&c.main, &["commit", "-qam", "ahead"]);
    c.assert_all_refused(
        &c.lane,
        &[],
        &[
            "scripts/cdo-speed here",
            "main's scripts/mem-floor",
            "rebase",
        ],
    );
    c.assert_takes(&c.main, &c.main);
}

/// ⟨TLS-349⟩ Main runs only when its set equals its HEAD: an edit in main refuses,
/// naming the file; so does a set file main's HEAD does not track (an untracked copy).
#[test]
fn check_refuses_a_main_dirty_in_the_set() {
    let c = Copies::new();
    c.assert_takes(&c.main, &c.main);
    let speed = c.main.join("scripts/cdo-speed");
    let before = std::fs::read(&speed).unwrap();
    c.edit(&c.main, "cdo-speed");
    c.assert_all_refused(
        &c.main,
        &[],
        &["differs from its HEAD in scripts/cdo-speed"],
    );
    std::fs::write(&speed, before).unwrap();
    c.assert_ran(&c.run(&c.main, &["x"], &[]), &c.main);
    repo_git(
        &c.main,
        &["rm", "-q", "--cached", "scripts/ir-cache-report-check"],
    );
    repo_git(&c.main, &["commit", "-qm", "untracked"]);
    assert!(c.main.join("scripts/ir-cache-report-check").is_file());
    c.assert_all_refused(
        &c.main,
        &[],
        &["scripts/ir-cache-report-check not a file at main's HEAD"],
    );
}

/// ⟨TLS-349⟩ No designation, a relative `main=`, a `main=` naming no folder, or no
/// `main=` at all: refused, nothing made.
#[test]
fn check_refuses_without_a_good_designation() {
    let c = Copies::new();
    c.designate(None);
    c.assert_all_refused(&c.lane, &[], &["names no main="]);
    let gone = format!("main={}\n", c.root.join("gone").display());
    for text in ["main=main\n", gone.as_str(), "land-worktree=/x\n"] {
        c.designate(Some(text));
        c.assert_all_refused(&c.lane, &[], &["main=", "alsem-designated"]);
    }
}

/// ⟨TLS-349⟩ No origin/master, or a set file origin/master lacks: refused.
#[test]
fn check_refuses_without_origin_master_or_a_set_file_in_it() {
    let c = Copies::new();
    repo_git(&c.main, &["update-ref", "-d", "refs/remotes/origin/master"]);
    c.assert_all_refused(&c.lane, &[], &["cannot read origin/master"]);
    // origin/master at a commit without target_heal.py; the lane keeps the file.
    let heal = c.lane.join("scripts/target_heal.py");
    let text = std::fs::read(&heal).unwrap();
    repo_git(&c.lane, &["rm", "-q", "scripts/target_heal.py"]);
    repo_git(&c.lane, &["commit", "-qm", "no heal"]);
    repo_git(
        &c.lane,
        &["update-ref", "refs/remotes/origin/master", "HEAD"],
    );
    std::fs::write(&heal, text).unwrap();
    c.assert_all_refused(
        &c.lane,
        &[],
        &["scripts/target_heal.py not a file at origin/master"],
    );
}

/// ⟨TLS-349⟩ A git that fails, and one that hangs past the check's git timeout
/// (shortened by its seam): refused, and the hang cut off.
#[test]
fn check_refuses_when_git_fails_or_hangs() {
    use std::os::unix::fs::PermissionsExt;
    let c = Copies::new();
    let bin = c.root.join("fake-git");
    std::fs::create_dir_all(&bin).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    for body in ["exit 128", "exec sleep 60"] {
        let git = bin.join("git");
        std::fs::write(&git, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let start = std::time::Instant::now();
        c.assert_all_refused(
            &c.lane,
            &[("PATH", &path), ("CDO_SLOT_TEST_GIT_TIMEOUT_S", "1")],
            &["git cannot read the repository"],
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "{body}: {:?}",
            start.elapsed()
        );
    }
}

/// ⟨TLS-349⟩ A handed-over run (`CDO_SLOT_HANDED=1`) runs only as main's copy: a lane
/// copy refuses it, even one equal to origin/master; main's runs.
#[test]
fn check_refuses_a_handover_to_a_copy_not_main() {
    let c = Copies::new();
    let handed = [("CDO_SLOT_HANDED", "1")];
    c.assert_all_refused(&c.lane, &handed, &["handed over", "not main's"]);
    c.assert_ran(&c.run(&c.main, &["x"], &handed), &c.main);
}

/// ⟨TLS-349⟩ status, probe and --help always run the called copy, on the real folder
/// too: here a lane copy that differs, with main differing and no designation.
/// ⟨TLS-370⟩ release no longer: it is checked, and refused here.
#[test]
fn check_skips_status_probe_and_help() {
    let c = Copies::new();
    c.edit(&c.lane, "cdo-speed");
    c.edit(&c.main, "cdo-speed");
    c.designate(None);
    for args in [&["status"][..], &["probe"], &["--help"], &["-h"]] {
        let (code, text, _) = c.run(&c.lane, args, &[]);
        assert_eq!(code, Some(0), "{args:?}: {text}");
        assert!(!text.contains("cdo-slot: refused:"), "{args:?}: {text}");
    }
    let (code, text, _) = c.run(&c.lane, &["release"], &[]);
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("cdo-slot: refused:"), "{text}");
}

/// ⟨TLS-349⟩ A set file that is a symlink (to identical bytes) or a FIFO counts as
/// different, never read through: the lane hands over to main.
#[test]
fn check_counts_a_symlink_or_fifo_sibling_as_different() {
    use std::os::unix::ffi::OsStrExt;
    let c = Copies::new();
    let floor = c.lane.join("scripts/mem-floor");
    std::fs::remove_file(&floor).unwrap();
    std::os::unix::fs::symlink(c.main.join("scripts/mem-floor"), &floor).unwrap();
    let got = c.run(&c.lane, &["x"], &[]);
    c.assert_ran(&got, &c.main);
    assert!(got.1.contains("scripts/mem-floor here"), "{}", got.1);
    repo_git(&c.lane, &["checkout", "--", "scripts/mem-floor"]);
    c.assert_ran(&c.run(&c.lane, &["x"], &[]), &c.lane);
    let clock = c.lane.join("scripts/awake-clock");
    std::fs::remove_file(&clock).unwrap();
    let name = std::ffi::CString::new(clock.as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o644) }, 0, "mkfifo");
    let got = c.run(&c.lane, &["x"], &[]);
    c.assert_ran(&got, &c.main);
    assert!(got.1.contains("scripts/awake-clock here"), "{}", got.1);
}

/// ⟨TLS-349, TLS-351⟩ The real folder is a folder, not a spelling: named through a
/// symlinked parent, it still counts as real (a differing copy hands over).
#[test]
fn check_finds_the_real_folder_through_a_symlinked_parent() {
    let c = Copies::new();
    let link = c.root.join("link");
    std::os::unix::fs::symlink(&c.root, &link).unwrap();
    c.edit(&c.lane, "cdo-speed");
    let real = link.join("slot");
    let got = c.run(
        &c.lane,
        &["x"],
        &[("CDO_SLOT_TEST_REAL_DIR", real.to_str().unwrap())],
    );
    c.assert_ran(&got, &c.main);
}

/// ⟨TLS-349⟩ A private slot folder (not the real one, or no real one at all) runs the
/// called copy, differing or not, as before.
#[test]
fn check_leaves_a_private_folder_alone() {
    let c = Copies::new();
    c.edit(&c.lane, "cdo-speed");
    c.designate(None);
    let other = c.root.join("other");
    std::fs::create_dir(&other).unwrap();
    let gone = c.root.join("gone");
    for real in [&other, &gone] {
        let got = c.run(
            &c.lane,
            &["x"],
            &[("CDO_SLOT_TEST_REAL_DIR", real.to_str().unwrap())],
        );
        c.assert_ran(&got, &c.lane);
    }
}

/// ⟨TLS-349⟩ A lane `scripts/cdo-slot` that is a symlink to main's copy is refused on
/// the real folder: it would run main's code with the lane's unchecked siblings (they
/// are sourced from beside the link). Nothing is made.
#[test]
fn check_refuses_a_cdo_slot_linked_from_another_folder() {
    let c = Copies::new();
    let link = c.lane.join("scripts/cdo-slot");
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(c.main.join("scripts/cdo-slot"), &link).unwrap();
    c.assert_all_refused(&c.lane, &[], &["is a link from another folder"]);
}

/// ⟨TLS-349⟩ The keeper checks again and never hands over: a lane `acquire --wait`
/// that passed the check while the slot was held, whose cdo-speed is edited while it
/// waits, takes nothing once the slot frees (its keeper refused, no hold left).
#[test]
fn check_the_keeper_refuses_a_set_edited_during_a_wait() {
    let c = Copies::new();
    let held = c
        .cmd(&c.main, "s1", SLOT_COMMANDS[0], &[])
        .output()
        .unwrap();
    assert_eq!(held.status.code(), Some(0), "{held:?}");
    let _ = std::fs::remove_file(c.mark());
    let mut waiter = Reap(
        c.cmd(
            &c.lane,
            "s2",
            &["acquire", "tls349", "waits", "--wait"],
            &[],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap(),
    );
    let queue = c.s.dir().join("queue");
    until("the waiter's ticket", &|| {
        std::fs::read_dir(&queue).is_ok_and(|mut d| d.next().is_some())
    });
    assert_eq!(
        c.marks(),
        [c.copy_of(&c.lane)],
        "the waiter passed the check"
    );
    c.edit(&c.lane, "cdo-speed");
    // Its own mark file: release passes the check by name, so it marks too.
    let elsewhere = c.root.join("release-mark");
    let elsewhere = [("TLS349_MARK", elsewhere.to_str().unwrap())];
    let freed = c
        .cmd(&c.main, "s1", &["release"], &elsewhere)
        .output()
        .unwrap();
    assert_eq!(freed.status.code(), Some(0), "{freed:?}");
    let (code, ended, text) = end_within(&mut waiter);
    assert!(ended, "the waiter never ended: {text}");
    assert_ne!(code, Some(0), "{text}");
    assert!(
        text.contains("its keeper ended (exit 6)")
            && text.contains("the keeper's scripts/cdo-speed here differ"),
        "{text}"
    );
    assert_eq!(
        c.marks(),
        [c.copy_of(&c.lane)],
        "the keeper got past its check"
    );
    until("free", &|| c.s.probe() == "held=0 own=0 timed=0");
}

/// ⟨TLS-349⟩ A bad CDO_SLOT_TEST_GIT_TIMEOUT_S is judged only where the check uses it:
/// status, probe and --help run; acquire, run, enter and (TLS-370) release are refused.
#[test]
fn check_judges_the_git_timeout_only_in_the_check() {
    let c = Copies::new();
    let bad = [("CDO_SLOT_TEST_GIT_TIMEOUT_S", "abc")];
    for args in [&["status"][..], &["probe"], &["--help"]] {
        let (code, text, _) = c.run(&c.lane, args, &bad);
        assert_eq!(code, Some(0), "{args:?}: {text}");
    }
    c.assert_all_refused(&c.lane, &bad, &["CDO_SLOT_TEST_GIT_TIMEOUT_S 'abc'"]);
    let (code, text, _) = c.run(&c.lane, &["release"], &bad);
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("CDO_SLOT_TEST_GIT_TIMEOUT_S 'abc'"), "{text}");
}

/// ⟨TLS-349⟩ A real folder not made yet is still the real one (compared by resolved
/// path): a first acquire that would make it is checked, refused here, and the folder
/// is not made.
#[test]
fn check_covers_a_real_folder_not_made_yet() {
    let c = Copies::new();
    std::fs::remove_dir(c.s.dir()).unwrap();
    c.designate(None);
    c.assert_all_refused(&c.lane, &[], &["names no main="]);
    assert!(!c.s.dir().exists(), "the folder was made");
}

/// ⟨TLS-349⟩ An entry Python would import instead of a set module (a package folder
/// `suspend_log/`, an extension `target_heal.so`), in the lane or in main: refused,
/// naming it. Python's own `__pycache__` is no such entry (TLS-354).
#[test]
fn check_refuses_a_module_shadow() {
    let c = Copies::new();
    let pycache = c.lane.join("scripts/__pycache__");
    std::fs::create_dir(&pycache).unwrap();
    c.assert_takes(&c.lane, &c.lane);
    let package = c.lane.join("scripts/suspend_log");
    std::fs::create_dir(&package).unwrap();
    c.assert_all_refused(&c.lane, &[], &["holds suspend_log,", "Python would import"]);
    std::fs::remove_dir(&package).unwrap();
    std::fs::write(c.main.join("scripts/target_heal.so"), "").unwrap();
    c.assert_all_refused(&c.main, &[], &["holds target_heal.so"]);
}

/// ⟨TLS-448⟩ cdo-slot's `field`, run alone (its text taken from the script): the first value of
/// a key named twice, nothing (and status 0, so `x=$(field k)` survives `set -e`) for a key
/// not there. Break (/work/.al-sem/tools-notes/tls448/proofs.md): print `$v` whole -> the first
/// row fails.
#[test]
fn cdo_slot_field_gives_the_first_value_or_nothing() {
    let text = std::fs::read_to_string(SLOT).unwrap();
    let start = text.find("\nfield() {\n").expect("cdo-slot defines field") + 1;
    let end = start + text[start..].find("\n}\n").expect("field's end") + 3;
    let script = format!(
        "set -euo pipefail\n{}snap=$'a=1\\nk=first\\nk=second\\nk2=\\nk2=x'\n\
         echo \"[$(field k)]\"\nx=$(field none)\necho \"[$x]\"\necho \"[$(field a)]\"\n\
         y=$(field k2)\necho \"[$y]\"\n",
        &text[start..end]
    );
    let out = crate::clean_env::command("bash")
        .args(["-c", &script])
        .output()
        .unwrap();
    let got = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{got}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // k2: an empty first value is the answer, never the next line's.
    assert_eq!(got, "[first]\n[]\n[1]\n[]\n");
}

/// ⟨TLS-448 review r1, sol⟩ cdo-slot's keeper check stays case-sensitive in a bash started
/// with `nocasematch` (as an inherited BASHOPTS gives it): ` _keep ` matches, ` _KEEP ` does
/// not. Run: cdo-slot's own `shopt -u nocasematch` line, then `is_keeper_cmd`, both taken from
/// the script. Break (proofs.md): drop that line -> the ` _KEEP ` row matches.
#[test]
fn cdo_slot_keeper_check_is_case_sensitive_under_nocasematch() {
    let text = std::fs::read_to_string(SLOT).unwrap();
    let shopt = "\nshopt -u nocasematch\n";
    let prologue = if text.contains(shopt) { shopt } else { "\n" };
    let start = text
        .find("\nis_keeper_cmd() {\n")
        .expect("cdo-slot defines is_keeper_cmd")
        + 1;
    let end = start + text[start..].find("\n}\n").expect("its end") + 3;
    let script = format!(
        "set -euo pipefail{prologue}{}\
         bash -c 'sleep 5; :' x _keep y >/dev/null 2>&1 & a=$!\n\
         bash -c 'sleep 5; :' x _KEEP y >/dev/null 2>&1 & b=$!\n\
         sleep 0.3\n\
         is_keeper_cmd $a && echo lower=yes || echo lower=no\n\
         is_keeper_cmd $b && echo upper=yes || echo upper=no\n\
         kill $a $b\n",
        &text[start..end]
    );
    let out = crate::clean_env::command("bash")
        .args(["-O", "nocasematch", "-c", &script])
        .output()
        .unwrap();
    let got = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        got,
        "lower=yes\nupper=no\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
