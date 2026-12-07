//! TLS-253: a composite answer (`alsem impact`, `alsem tests`) computed in a
//! child process that asks its front end for the parts.
//!
//! Both commands are coordinators: they ask for parts (each an engine
//! command), then compute and render the answer from them. Under `alsem mcp`
//! the parts run in the front end's engine children (its admission, cancel
//! and freshness stay there), but the coordinator's own work (the
//! comparison, the impact base side, the delta, the render) is engine logic,
//! and the protocol endpoint must run none: a panic there would end the
//! endpoint (an abort under `release-ship`), which the context-server design
//! keeps in children ("a crash kills the child, never the protocol
//! endpoint", spec 2026-11-01). So the front end starts the CLI command
//! itself with the hidden [`PARTS_FROM_PARENT`] switch: the child asks for
//! each part on its stdout ([`Ask`]) and reads the answer on its stdin
//! ([`Reply`]); its last message is the rendered answer. A child that dies
//! is an error answer for that one call ([`run_child`]); the front end
//! serves on.
//!
//! A message is one compact JSON object on one line. The pipe joins two
//! processes of the same binary, so a line has no size limit: a part's
//! answer on a large workspace can pass the engine wire's 16 MiB.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::test_select::run::Target;
use crate::engine::test_select::universe::TestUniverse;

/// The hidden switch that makes `alsem impact` / `alsem tests` ask its
/// parent for the parts.
pub const PARTS_FROM_PARENT: &str = "--parts-from-parent";

/// The child's messages.
#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Ask {
    /// Run a part on the production engine (`universe` none) or on that
    /// test universe, with `stdin` as its standard input.
    Part {
        universe: Option<TestUniverse>,
        argv: Vec<String>,
        stdin: Option<String>,
    },
    /// Run the impact base side's one-shot part.
    Base { argv: Vec<String>, stdin: String },
    /// The answer.
    Done(Composed),
    /// No answer: the coordinator's error, as the CLI prints it.
    Failed { message: String },
}

/// The front end's messages.
#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Reply {
    /// The first message: the call's diff text, which the child reads
    /// where the CLI reads `--diff -`, and the call's scratch folder (the
    /// front end removes it once the child has ended, killed or not).
    Start {
        diff_text: Option<String>,
        scratch: Option<PathBuf>,
        /// The front end holds the folder's lock: the child must hold it
        /// too, or refuse the call (sol r6).
        scratch_locked: bool,
    },
    /// A part's answer, and the inputs stamp of the main part's revision
    /// (none before it ran, and on a one-shot run).
    Answered {
        value: Value,
        inputs_stamp: Option<String>,
    },
    /// The part was not computed, and why.
    NotComputed { message: String },
}

/// A rendered composite answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Composed {
    pub text: String,
    pub exit: u8,
    /// What the exit code means (impact's §6.3 outcome; none for tests).
    pub outcome: Option<String>,
    pub summary: Value,
}

fn write_line<T: Serialize>(out: &mut dyn Write, message: &T) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(message).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    out.write_all(&bytes)?;
    out.flush()
}

fn read_line<T: for<'de> Deserialize<'de>>(input: &mut dyn BufRead) -> Result<Option<T>, String> {
    let mut line = String::new();
    match input.read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) => serde_json::from_str(&line)
            .map(Some)
            .map_err(|e| format!("a line that is not a message: {e}")),
        Err(e) => Err(e.to_string()),
    }
}

/// The child's end: asks its parent for the parts.
pub struct Parent {
    input: BufReader<std::io::Stdin>,
    output: Box<dyn Write>,
    stamp: Option<String>,
    scratch: Option<PathBuf>,
    /// A shared lock on the call folder's lock file, held while this
    /// process lives, so a sweep never takes a folder this child still uses
    /// after its front end died (sol r5).
    _held: Option<std::fs::File>,
}

impl Parent {
    /// Take the protocol stream (stdout; a stray print goes to stderr) and
    /// read the start: the parent and the call's diff text.
    pub fn open() -> Result<(Parent, Option<String>), String> {
        let output = crate::engine::host::child::protocol_stdout()
            .map_err(|e| format!("the protocol stream: {e}"))?;
        let mut parent = Parent {
            input: BufReader::new(std::io::stdin()),
            output: Box::new(output),
            stamp: None,
            scratch: None,
            _held: None,
        };
        match parent.read()? {
            Reply::Start {
                diff_text,
                scratch,
                scratch_locked,
            } => {
                if let (Some(d), true) = (&scratch, scratch_locked) {
                    let f = std::fs::File::open(d.join(CALL_LOCK))
                        .map_err(|e| format!("the call folder's lock: {e}"))?;
                    f.try_lock_shared()
                        .map_err(|e| format!("the call folder's lock: {e}"))?;
                    parent._held = Some(f);
                }
                parent.scratch = scratch;
                Ok((parent, diff_text))
            }
            other => Err(format!("the front end did not start the call: {other:?}")),
        }
    }

    fn read(&mut self) -> Result<Reply, String> {
        read_line(&mut self.input)?.ok_or_else(|| "the front end closed the pipe".to_string())
    }

    fn send(&mut self, ask: &Ask) -> Result<(), String> {
        write_line(&mut *self.output, ask).map_err(|e| format!("the front end's pipe: {e}"))
    }

    fn answer(&mut self) -> Result<Value, String> {
        match self.read()? {
            Reply::Answered {
                value,
                inputs_stamp,
            } => {
                self.stamp = inputs_stamp;
                Ok(value)
            }
            Reply::NotComputed { message } => Err(message),
            Reply::Start { .. } => Err("the front end started the call twice".into()),
        }
    }

    /// Run one part through the front end.
    pub fn part(
        &mut self,
        target: Target<'_>,
        argv: Vec<String>,
        stdin: Option<String>,
    ) -> Result<Value, String> {
        let universe = match target {
            Target::Production => None,
            Target::Tests(u) => Some(u.clone()),
        };
        self.send(&Ask::Part {
            universe,
            argv,
            stdin,
        })?;
        self.answer()
    }

    /// Run the impact base side's part through the front end.
    pub fn base(&mut self, argv: Vec<String>, stdin: String) -> Result<Value, String> {
        #[cfg(any(feature = "engine-test-hooks", debug_assertions))]
        if let Some(crate::engine::host::test_hooks::Hook::SleepInCompose(ms)) =
            crate::engine::host::test_hooks::from_env()
        {
            // A process of its own that writes into the call's folder
            // later, as a `tar` still extracting would: the kill must reach
            // it too.
            #[cfg(unix)]
            if let Some(dir) = &self.scratch {
                let _ = Command::new("sh")
                    .args([
                        "-c",
                        "sleep 2; mkdir -p \"$1/late\" && touch \"$1/late/file\"",
                    ])
                    .arg("sh")
                    .arg(dir)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
            std::thread::sleep(Duration::from_millis(ms));
        }
        self.send(&Ask::Base { argv, stdin })?;
        self.answer()
    }

    /// The inputs stamp the front end sent with its latest answer.
    pub fn stamp(&self) -> Option<String> {
        self.stamp.clone()
    }

    /// The call's scratch folder: where the base copies go (sol r2: a
    /// killed child cannot remove its own, so the front end does).
    pub fn scratch(&self) -> Option<PathBuf> {
        self.scratch.clone()
    }

    /// Send the answer (or the coordinator's error): the child's last
    /// message.
    pub fn finish(mut self, answer: Result<Composed, String>) -> Result<(), String> {
        #[cfg(any(feature = "engine-test-hooks", debug_assertions))]
        if crate::engine::host::test_hooks::from_env()
            == Some(crate::engine::host::test_hooks::Hook::PanicInCompose)
        {
            crate::engine::host::test_hooks::no_core_dumps("alsem compose");
            panic!("test seam: the compose child panics before its answer");
        }
        let ask = match answer {
            Ok(c) => Ask::Done(c),
            Err(message) => Ask::Failed { message },
        };
        self.send(&ask)
    }
}

/// Serves a part: its target, argv and standard input.
pub type ServePart<'a> =
    dyn FnMut(Target<'_>, Vec<String>, Option<String>) -> Result<Value, String> + 'a;

/// Serves the impact base side's part: its argv and standard input.
pub type ServeBase<'a> = dyn FnMut(Vec<String>, String) -> Result<Value, String> + 'a;

/// How the front end serves a child's asks.
pub struct Serve<'a> {
    pub part: &'a mut ServePart<'a>,
    /// `None`: the call has no base side.
    pub base: Option<&'a mut ServeBase<'a>>,
    /// The inputs stamp sent with each answer.
    pub stamp: &'a dyn Fn() -> Option<String>,
}

/// The most of a child's stderr the front end keeps (its tail), so a child
/// that prints without end cannot grow the endpoint's memory.
const STDERR_KEPT: usize = 16 * 1024;

/// How long the front end waits for a dead child's stderr to end (a
/// process the child started may still hold it).
const STDERR_GRACE: Duration = Duration::from_secs(1);

/// Run `program argv --parts-from-parent` (environment `env`, the call's
/// `diff_text`) and serve its asks until it answers: the answer, or why
/// there is none (its error, or how it ended, with its stderr's tail).
/// `cancel` set kills the child (its parts are cancelled by `serve`).
/// `scratch_in`: the child gets a new folder there for the call's scratch
/// work, removed here once the child and every process it started have
/// ended (none when it cannot be made: the child then uses its own).
pub fn run_child(
    program: &Path,
    env: &[(OsString, OsString)],
    argv: &[String],
    diff_text: Option<&str>,
    scratch_in: Option<&Path>,
    cancel: &AtomicBool,
    serve: Serve<'_>,
) -> Result<Composed, String> {
    let what = argv.first().map_or("compose", String::as_str).to_string();
    // Dropped (removed) at the end of this function, after the child's wait.
    let scratch = scratch_in.and_then(call_folder);
    // Right after the subcommand: an argv ends `-- <workspace>`.
    let (command, rest) = argv.split_first().ok_or("an empty argv")?;
    let mut command = {
        let mut c = Command::new(program);
        c.arg(command).arg(PARTS_FROM_PARENT).args(rest);
        c
    };
    // A kill reaches the `git archive | tar` it runs too (sol r3, r4).
    tree::Tree::prepare(&mut command);
    let child = command
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("the {what} child could not start: {e}"))?;
    let mut child = child;
    // Never run uncontained (sol r5): a cancel must reach all it starts.
    let tree = match tree::Tree::adopt(&child) {
        Ok(t) => t,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("the {what} child could not be contained: {e}"));
        }
    };
    let mut to_child = child.stdin.take().ok_or("the child has no stdin")?;
    let from_child = child.stdout.take().ok_or("the child has no stdout")?;
    let mut err = child.stderr.take().ok_or("the child has no stderr")?;
    // The stderr tail, filled by a thread that is never joined: a process
    // the child started can hold the stream after the child has ended.
    let tail = Arc::new(Mutex::new(Vec::new()));
    let stderr = {
        let tail = Arc::clone(&tail);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n @ 1..) = std::io::Read::read(&mut err, &mut buf) {
                let mut t = tail.lock().unwrap_or_else(|p| p.into_inner());
                t.extend_from_slice(&buf[..n]);
                let over = t.len().saturating_sub(STDERR_KEPT);
                t.drain(..over);
            }
        })
    };
    let child = Mutex::new(child);
    let (done, watching) = std::sync::mpsc::channel::<()>();
    let watched = &child;
    let watched_tree = &tree;
    // A folder without a lock goes by its age: kept young while the call
    // lives (sol r8).
    let lockless = scratch
        .as_ref()
        .filter(|f| f.lock.is_none())
        .map(|f| f.dir.path().to_path_buf());
    let ended = std::thread::scope(|s| {
        // A cancelled call kills the child, whatever it is doing; the
        // served call's end (`done` dropped) ends the watch at once.
        s.spawn(move || {
            let mut touched = std::time::Instant::now();
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                watching.recv_timeout(Duration::from_millis(50))
            {
                if cancel.load(Ordering::SeqCst) {
                    watched_tree.kill();
                    let _ = watched.lock().unwrap_or_else(|p| p.into_inner()).kill();
                    return;
                }
                if let Some(dir) = &lockless
                    && touched.elapsed() >= CALL_FOLDER_TOUCH
                {
                    touched = std::time::Instant::now();
                    let _ =
                        open_folder(dir).and_then(|f| f.set_modified(std::time::SystemTime::now()));
                }
            }
        });
        let ended = serve_asks(
            &what,
            &mut to_child,
            from_child,
            diff_text,
            scratch.as_ref(),
            serve,
        );
        drop(done);
        ended
    });
    let mut child = child.into_inner().unwrap_or_else(|p| p.into_inner());
    // A child whose stream ended without an answer is ending: a moment to
    // exit keeps its own status and last stderr line (Fable r2). An
    // answered child has nothing left to do. Never wait on one that does
    // not end.
    if ended.is_none() {
        let grace = std::time::Instant::now() + STDERR_GRACE;
        while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < grace {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    tree.kill();
    let _ = child.kill();
    let status = child.wait();
    // The call's folder is removed (at the return) only once nothing of the
    // tree is left to write there.
    let grace = std::time::Instant::now() + STDERR_GRACE;
    while (!stderr.is_finished() || tree.alive()) && std::time::Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(10));
    }
    ended.unwrap_or_else(|| {
        let status = status.map_or_else(|e| e.to_string(), |s| s.to_string());
        let tail = tail.lock().unwrap_or_else(|p| p.into_inner());
        Err(format!(
            "the {what} child ended without an answer ({status}){}",
            tail_of(&tail)
        ))
    })
}

/// The name every call folder starts with (only these are ever swept: the
/// folder may be the system's temporary folder, Fable r4).
const CALL_PREFIX: &str = "alsem-call-";

/// The lock file a live call holds in its folder.
const CALL_LOCK: &str = ".held";

/// How old a call folder with no lock file is before a call removes it (a
/// front end killed between making the folder and locking it).
const CALL_FOLDER_STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// How often a live call without a lock marks its folder young, well
/// inside [`CALL_FOLDER_STALE`].
const CALL_FOLDER_TOUCH: Duration = Duration::from_secs(60 * 60);

/// How old a call folder with a free lock is before a call removes it: the
/// time a child has to take its own lock after its start (sol r6: a front
/// end that died in between leaves a free lock on a folder its child is
/// about to use).
const CALL_LOCK_HANDOFF: Duration = Duration::from_secs(10 * 60);

/// A call's scratch folder, its lock held (shared: the child holds it too)
/// while the call runs; `None` on a file system without locks (the folder
/// is still the call's own, and removed with it). The lock drops first (a
/// field order), then the folder is removed.
struct CallFolder {
    lock: Option<std::fs::File>,
    dir: tempfile::TempDir,
}

/// A new call folder in `dir`, after removing those whose call has ended
/// without removing its own (a killed front end: its lock is free); `None`
/// when it cannot be made (an unwritable state folder must not fail the
/// call, Fable r3).
fn call_folder(dir: &Path) -> Option<CallFolder> {
    std::fs::create_dir_all(dir).ok()?;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if !e.file_name().to_string_lossy().starts_with(CALL_PREFIX) {
            continue;
        }
        let older_than = |limit: Duration| {
            e.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > limit)
        };
        // The lock decides, never the age alone, while there is a lock
        // file: a long call keeps its folder (sol r4), and so does a child
        // whose front end died (its own shared lock, sol r5). The probe's
        // lock is released at the end of the match, before the removal.
        let ended = match std::fs::File::open(e.path().join(CALL_LOCK)) {
            Ok(f) => older_than(CALL_LOCK_HANDOFF) && f.try_lock().is_ok(),
            Err(_) => older_than(CALL_FOLDER_STALE),
        };
        if ended {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let dir = tempfile::Builder::new()
        .prefix(CALL_PREFIX)
        .tempdir_in(dir)
        .ok()?;
    // A folder without a lock is still better than none (sol r6): the child
    // then makes its base copy here, which this call removes, not in the
    // shared folder a cancel would leave it in.
    let held = dir.path().join(CALL_LOCK);
    let lock = std::fs::File::create(&held)
        .ok()
        .filter(|f| f.try_lock_shared().is_ok());
    if lock.is_none() {
        // No lock file left behind: a folder of a crashed call then goes by
        // its age, never kept for good by a lock no sweep can take (sol r7).
        let _ = std::fs::remove_file(&held);
    }
    Some(CallFolder { lock, dir })
}

/// A folder opened so its times can be set (Windows opens a folder only
/// with backup semantics, Fable r5).
fn open_folder(dir: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
    }
    #[cfg(not(windows))]
    std::fs::File::open(dir)
}

/// The compose child and every process it starts, so one kill reaches them
/// all and nothing writes into the call's folder after it (sol r3, r4): its
/// own process group on Unix.
#[cfg(unix)]
mod tree {
    use std::process::{Child, Command};

    pub struct Tree(i32);

    impl Tree {
        /// Before the spawn: the child leads a new process group.
        pub fn prepare(command: &mut Command) {
            std::os::unix::process::CommandExt::process_group(command, 0);
        }

        pub fn adopt(child: &Child) -> Result<Tree, String> {
            i32::try_from(child.id())
                .map(Tree)
                .map_err(|e| format!("process id {}: {e}", child.id()))
        }

        /// Kill every process of the group.
        pub fn kill(&self) {
            // SAFETY: a plain signal. The group's id is the child's pid,
            // which the kernel does not hand out while the group has a
            // member; only once the group is empty and the child reaped
            // could a new group leader take it, and then this signal would
            // be the only one sent to it (Fable r4).
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }

        /// Whether a process of the group is still there.
        pub fn alive(&self) -> bool {
            // SAFETY: signal 0 only checks that the group exists.
            unsafe { libc::kill(-self.0, 0) == 0 }
        }
    }
}

/// The compose child and every process it starts (sol r4): a job object on
/// Windows.
#[cfg(windows)]
mod tree {
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };

    pub struct Tree(HANDLE);

    // SAFETY: a job object's handle may be used from any thread.
    unsafe impl Send for Tree {}
    unsafe impl Sync for Tree {}

    fn size_u32<T>() -> u32 {
        u32::try_from(size_of::<T>()).unwrap_or(u32::MAX)
    }

    impl Tree {
        pub fn prepare(_: &mut Command) {}

        /// The child joins a new job before it reads its start, so before
        /// it starts anything: what it starts joins the job too. The job
        /// dies with its last handle, so with the front end (sol r5). Any
        /// failure is an error: the call is refused, never run uncontained.
        pub fn adopt(child: &Child) -> Result<Tree, String> {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: plain calls on a handle this function owns (closed by
            // `Tree`'s drop from here on), and on the child's own handle.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(format!("a job object: {}", std::io::Error::last_os_error()));
                }
                let tree = Tree(job);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
                ) == 0
                {
                    return Err(format!(
                        "the job's limits: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                if AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                    return Err(format!(
                        "joining the job: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                Ok(tree)
            }
        }

        /// Kill every process of the job.
        pub fn kill(&self) {
            // SAFETY: the job's handle is open while `self` lives.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// Whether a process of the job is still there (a failed query
        /// counts as yes: the caller's wait is bounded).
        pub fn alive(&self) -> bool {
            // SAFETY: a plain query into a zeroed struct of its own size.
            unsafe {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_u32::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>(),
                    std::ptr::null_mut(),
                ) == 0
                    || info.ActiveProcesses > 0
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            // SAFETY: the handle is this struct's own.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Send the start, then serve the child's asks until its answer
/// (`Some`), or the end of its stream (`None`).
fn serve_asks(
    what: &str,
    to_child: &mut dyn Write,
    from_child: impl std::io::Read,
    diff_text: Option<&str>,
    scratch: Option<&CallFolder>,
    serve: Serve<'_>,
) -> Option<Result<Composed, String>> {
    let mut from_child = BufReader::new(from_child);
    // A failed write means the child has ended: its end of the stream says how.
    let mut reply = |r: &Reply| {
        let _ = write_line(&mut *to_child, r);
    };
    reply(&Reply::Start {
        diff_text: diff_text.map(str::to_string),
        scratch: scratch.map(|f| f.dir.path().to_path_buf()),
        scratch_locked: scratch.is_some_and(|f| f.lock.is_some()),
    });
    let Serve {
        part,
        mut base,
        stamp,
    } = serve;
    let answered = |r: Result<Value, String>| match r {
        Ok(value) => Reply::Answered {
            value,
            inputs_stamp: stamp(),
        },
        Err(message) => Reply::NotComputed { message },
    };
    loop {
        match read_line::<Ask>(&mut from_child) {
            Ok(None) => return None,
            Err(e) => return Some(Err(format!("the {what} child wrote {e}"))),
            Ok(Some(Ask::Part {
                universe,
                argv,
                stdin,
            })) => {
                let target = match &universe {
                    None => Target::Production,
                    Some(u) => Target::Tests(u),
                };
                reply(&answered(part(target, argv, stdin)));
            }
            Ok(Some(Ask::Base { argv, stdin })) => {
                let r = match base.as_mut() {
                    Some(run) => run(argv, stdin),
                    None => Err("this call has no base side".into()),
                };
                reply(&answered(r));
            }
            Ok(Some(Ask::Done(c))) => return Some(Ok(c)),
            Ok(Some(Ask::Failed { message })) => return Some(Err(message)),
        }
    }
}

/// The last lines of `stderr`, for an error message (empty when none).
fn tail_of(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return String::new();
    }
    let from = lines.len().saturating_sub(5);
    format!(": {}", lines[from..].join(" | "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Make `dir` look `secs` old.
    fn aged(dir: &Path, secs: u64) {
        let then = std::time::SystemTime::now() - Duration::from_secs(secs);
        std::fs::File::open(dir)
            .unwrap()
            .set_modified(then)
            .unwrap();
    }

    /// sol r4, r6, Fable r4: making a call folder removes only the folders
    /// of ours whose call has ended (their lock is free, past the hand-off
    /// time); a live call's folder stays however long it runs, a young one
    /// with a free lock stays (its child may not have locked it yet), and a
    /// folder not named as ours is never touched, even with a free lock file.
    ///
    /// DISCRIMINATION (2026-12-07, proofs.md 10, 11, 13): the lock probe
    /// made always true fails it at "a live call keeps its folder"; the name
    /// check dropped fails it at "a folder not ours is kept"; the hand-off
    /// age dropped fails it at "a young folder is kept"; restored, passes.
    #[test]
    fn a_new_call_folder_sweeps_only_ended_calls_of_ours() {
        let root = tempfile::tempdir().unwrap();
        let hour = 60 * 60;
        let live = call_folder(root.path()).expect("a folder");
        aged(live.dir.path(), hour);
        let free = |name: &str| {
            let d = root.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(CALL_LOCK), "").unwrap();
            d
        };
        let ended = free(&format!("{CALL_PREFIX}ended"));
        aged(&ended, hour);
        let young = free(&format!("{CALL_PREFIX}young"));
        let other = free("call-not-ours");
        aged(&other, hour);
        let next = call_folder(root.path()).expect("a second folder");
        assert!(live.dir.path().exists(), "a live call keeps its folder");
        assert!(!ended.exists(), "an ended call's folder goes");
        assert!(young.exists(), "a young folder is kept");
        assert!(other.exists(), "a folder not ours is kept");
        let (live_path, next_path) = (live.dir.path().to_path_buf(), next.dir.path().to_path_buf());
        drop((live, next));
        assert!(
            !live_path.exists() && !next_path.exists(),
            "a call's folder goes with it"
        );
    }
}
