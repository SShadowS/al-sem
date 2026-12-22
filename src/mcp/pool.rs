//! The engine pool behind every context-server front end (design r7 §8, §9):
//! one worker thread per (workspace, universe), each owning that pair's
//! engine child through an [`EngineFront`], and the call path that turns a
//! validated tool call into one bounded answer frame.
//!
//! Two front ends drive it: `alsem mcp` ([`super::serve`]) and the editor's
//! LSP server (`crate::lsp::engine`, the `al-call-hierarchy/…` custom
//! requests). The pool knows nothing of either wire format: a [`Transport`]
//! wraps an envelope into the front end's response, writes a frame, reports
//! progress, and says what a cancelled request gets (MCP: nothing; LSP: a
//! `RequestCancelled` error). Everything else, and so every envelope byte,
//! is the same for both: the children bound (`--max-children`), the per
//! engine queue depth (`busy`), cancellation (`session/cancel` for the
//! running call), `session/refresh`, the output folder, and frame bounding.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::output::{OutputSink, SinkError};
use super::tools::{self, CommandCall, EngineCall, Universe};
use super::{Decide, WORKER_QUEUE_DEPTH, codes};
use crate::engine::batch::output::SUMMARY_CAP_BYTES;
use crate::engine::host::AskParams;
use crate::engine::host::front::{AskStderr, EngineFront, FrontConfig};
use crate::wire::{
    Answer, FailedOutcome, MAX_FRAME_BYTES, Outcome, SpillFile, SpillKind, Stderr, Stdout,
    bound_frame, encode_frame,
};

/// What a front end supplies for its wire format.
pub trait Transport: Send + Sync {
    /// The whole response message to request `id` whose result is `body`
    /// (an envelope, a refresh body or a status). `output`: the CLI's JSON
    /// parsed, when the stdout is inline JSON (MCP's `structuredContent`).
    fn response(&self, id: &Value, body: &Value, is_error: bool, output: Option<Value>) -> Value;
    /// Write one encoded frame (a response, or an error response).
    fn send(&self, frame: &[u8]);
    /// Request `id`, cancelled by the client, has ended: dropped while
    /// queued (`frame` is `None`), or answered after the cancel reached
    /// the engine (`frame` is the response that would have been sent).
    fn cancelled(&self, id: &Value, frame: Option<&[u8]>);
    /// A progress report for a call that asked for one with `token`:
    /// `done` 0 when the engine is asked, 1 when it answered.
    fn progress(&self, token: &Value, done: u32, message: &str);
}

/// The engine children's configuration (design §7).
#[derive(Clone, Debug)]
pub struct ChildConfig {
    /// Each child's `--memory-budget`: (cross-app, single-app).
    pub budgets: (u64, u64),
    /// Start each child with `--low-mem`.
    pub low_mem: bool,
    /// Each child's `--idle-timeout` in seconds (0: never).
    pub idle_timeout_secs: u64,
    /// The most children alive at once.
    pub max_children: usize,
}

/// How a pool starts its children.
pub struct PoolConfig {
    /// The `alsem` binary the engine children run.
    pub program: PathBuf,
    /// Extra environment for the engine children.
    pub child_env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    pub children: ChildConfig,
    /// The front end's private output folder (design §10).
    pub sink: OutputSink,
    /// The front end's answers to a command line's file-system questions.
    pub decide: Arc<dyn Decide>,
}

/// A call the pool queues on its engine's worker.
pub enum Request {
    /// A command tool: the CLI command line it became.
    Command {
        call: CommandCall,
        /// The client's progress token, when it asked for progress.
        progress: Option<Value>,
    },
    /// `session/refresh {wait}` (after leaving a failed state).
    Refresh(EngineCall),
}

/// The engines' key.
type Key = (String, Universe);

/// Why a call was not queued (the children bound, a full queue).
struct Refused {
    universe: Universe,
    message: String,
}

/// One part of a composite request ([`Pool::run_composite`]).
#[derive(Debug)]
pub enum SubOutcome {
    /// The part's response message, as the transport wrapped it.
    Answered(Value),
    /// Why the part was not computed (its engine could not be admitted, or
    /// it ended unanswered).
    NotComputed(String),
}

/// What a status shows of one engine, published by its worker.
#[derive(Default)]
struct Snapshot {
    started: bool,
    hello: Option<crate::engine::host::Hello>,
    child: Option<crate::engine::host::ChildStatus>,
    spawns: u64,
    deaths: u64,
    retired: u64,
    completed: u64,
    last_failure: Option<(FailedOutcome, String)>,
    stderr_tail: String,
    backoff_ms: u128,
    running_tool: Option<String>,
    /// What the running call is doing (MCP output plan 3c): `asking` until
    /// the child reports a phase, then the child's `pin` (freshness check
    /// and, when the inputs changed, the build), `prepare`, `compute`; or
    /// `refresh`. `None` when idle.
    activity: Option<(&'static str, Instant)>,
    /// When `child` (the child's `session/status`) was last read.
    child_read_at: Option<Instant>,
    /// The published revision's input descriptor (agent-tasks design §1.2
    /// M0-6), read once per generation after a call; immutable, so a reader
    /// holds its `Arc` without asking the child.
    /// Keyed by `<engineInstanceId>/<generation>`.
    descriptor: Option<(String, Arc<Value>)>,
    /// The last `alsem_refresh` (agent-tasks design §2.3 refresh state).
    refresh: RefreshTrack,
}

/// An `alsem_refresh`'s state (agent-tasks design §2.3): `idle` (none yet),
/// `queued` (waiting for its worker, or an unwaited one the child runs on
/// its own until a later call shows its outcome), `running` (its worker
/// runs it), `completed`, `failed`. Never inferred from a command.
#[derive(Default)]
struct RefreshTrack {
    state: Option<&'static str>,
    wait: bool,
    queued_unix_ms: Option<u64>,
    started_unix_ms: Option<u64>,
    finished_unix_ms: Option<u64>,
    /// `rebuilt` or `already-fresh`, once known.
    did: Option<&'static str>,
    class: Option<String>,
    generation: Option<u64>,
    duration_ms: Option<u64>,
    error: Option<String>,
    /// The child's builds counter when an unwaited refresh was handed to
    /// it: a later status with more builds shows it rebuilt.
    builds_before: Option<u64>,
}

impl RefreshTrack {
    fn json(&self) -> Value {
        json!({
            "state": self.state.unwrap_or("idle"),
            "waited": self.state.map(|_| self.wait),
            "queuedAtUnixMs": self.queued_unix_ms,
            "startedAtUnixMs": self.started_unix_ms,
            "finishedAtUnixMs": self.finished_unix_ms,
            "did": self.did,
            "class": self.class,
            "generation": self.generation,
            "durationMs": self.duration_ms,
            "error": self.error,
        })
    }
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A session's build class (`session/status`'s `lastBuildClass`) by the
/// session's own class names.
pub fn class_name(letter: &str) -> &str {
    match letter {
        "B" => "BodyOnly",
        "S" => "Declaration",
        "P" => "Package",
        "cold" => "Cold",
        "needs" => "Needs",
        other => other,
    }
}

/// One engine as a status reports it: its key, the snapshot's operator data
/// and the published input descriptor.
pub struct EngineRow {
    pub workspace: String,
    pub universe: Universe,
    pub details: Value,
    pub descriptor: Option<Arc<Value>>,
    /// A production engine's: the `.al-sem.json` `testApps` identity its
    /// workspace's last `alsem_tests` answer was discovered under (`None`
    /// before one, and for a test-universe engine).
    pub test_config: Option<Value>,
}

/// A running command's bookkeeping: when it was queued, its cancel flag and
/// the worker's published state (its `activity`).
struct Running<'a> {
    queued: Instant,
    cancel: &'a AtomicBool,
    snapshot: &'a Mutex<Snapshot>,
}

/// The child's phase name as [`Snapshot::activity`] keeps it.
fn activity_name(phase: &str) -> &'static str {
    match phase {
        "pin" => "pin",
        "prepare" => "prepare",
        "compute" => "compute",
        _ => "asking",
    }
}

/// A process's resident set and its peak, in bytes, read now from
/// `/proc/<pid>/status` (Linux); `None` elsewhere or when it is gone.
fn live_rss(pid: u32) -> Option<(u64, u64)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib = |key: &str| -> Option<u64> {
        s.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|n| n.parse().ok())
    };
    Some((kib("VmRSS:")? * 1024, kib("VmHWM:")? * 1024))
}

/// `alsem_status`'s freshness block for one engine (MCP output plan 3c, S2):
/// the revision that answers (`generation`, `inputsStamp`), the last build
/// (class, start, duration), whether a build may be running now, and the
/// child's memory (read live from the OS where it can be, else the child's
/// own last report). `now` is passed in so a test can state it.
fn freshness(s: &Snapshot, now: Instant) -> Value {
    let child = s.child.as_ref();
    let session = child.and_then(|c| c.session.as_ref());
    let revision = child.and_then(|c| c.revision.as_ref()).map(|r| {
        json!({
            "generation": r.generation,
            "inputsStamp": r.inputs_stamp,
            "engineInstanceId": r.engine_instance_id,
        })
    });
    let last_build = session.filter(|s| s["lastBuildMs"].is_u64()).map(|s| {
        json!({
            "class": s["lastBuildClass"],
            "startedAtUnixMs": s["lastBuildStartedUnixMs"],
            "durationMs": s["lastBuildMs"],
            "builds": s["builds"],
            "discardedBuilds": s["discardedBuilds"],
        })
    });
    let (activity, since) = match s.activity {
        Some((a, at)) => (
            a,
            Some(now.saturating_duration_since(at).as_millis() as u64),
        ),
        None => ("idle", None),
    };
    let pid = s.hello.as_ref().map(|h| h.pid);
    let live = pid.and_then(live_rss);
    let reported = child
        .and_then(|c| c.memory.as_ref())
        .and_then(|m| m["rssBytes"].as_u64());
    // Freshness checks that found the revision current, and the last check's
    // time: an ask or refresh with nothing changed builds nothing.
    let checks = session.map(|s| {
        json!({
            "freshHits": s["freshHits"],
            "lastCheckUs": s["lastCheckUs"],
        })
    });
    json!({
        "revision": revision,
        "lastBuild": last_build,
        "checks": checks,
        "activity": activity,
        "activityMs": since,
        // `null`: an unwaited refresh started a build the child runs on its
        // own; the next call (or a waited refresh) settles it.
        "building": match activity {
            "pin" | "refresh" => json!(true),
            "refresh-started" => Value::Null,
            _ => json!(false),
        },
        "rssBytes": live.map(|l| l.0).or(reported),
        "peakRssBytes": live.map(|l| l.1),
        "rssSource": if live.is_some() { "live" } else if reported.is_some() { "lastStatus" } else { "none" },
        "countersAgeMs": s.child_read_at.map(|at| now.saturating_duration_since(at).as_millis() as u64),
    })
}

/// A queued job.
enum Job {
    Command {
        id: Value,
        call: CommandCall,
        progress: Option<Value>,
        queued: Instant,
        /// Set by the client's cancellation.
        cancel: Arc<AtomicBool>,
        /// A composite's part: the answer frame goes here, not to the
        /// transport (an empty frame: dropped while queued).
        reply: Option<Sender<Vec<u8>>>,
    },
    Refresh {
        id: Value,
        call: EngineCall,
        cancel: Arc<AtomicBool>,
    },
    /// End the engine child (the `--max-children` bound): the worker stays,
    /// and its next job starts a new child.
    Retire,
    /// `session/notifyChanged` for these paths, to a running child only
    /// (a child started later checks the disk anyway).
    Notify(Vec<PathBuf>),
}

/// One engine's worker.
struct Worker {
    tx: Sender<Job>,
    pending: Arc<AtomicUsize>,
    snapshot: Arc<Mutex<Snapshot>>,
    thread: std::thread::JoinHandle<()>,
    /// When a call was last handed to it (least recently used goes first).
    last_used: Instant,
}

/// What every worker shares.
struct Shared {
    transport: Arc<dyn Transport>,
    sink: OutputSink,
    decide: Arc<dyn Decide>,
    program: PathBuf,
    child_env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    in_flight: Mutex<HashSet<String>>,
    /// The cancel flag of every queued or running engine call, by id.
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    closing: AtomicBool,
    children: ChildConfig,
    /// The test universes' descriptors, by their engine's workspace (the
    /// test app's folder), registered by `run_tests` before a part is queued.
    test_universes: Mutex<HashMap<String, crate::engine::test_select::universe::TestUniverse>>,
    /// The `.al-sem.json` `testApps` identity each production workspace's
    /// last `alsem_tests` answer was discovered under (its roots part's
    /// `scope.testConfig`): `alsem_status` compares it with the disk
    /// (category `test-config`, milestone C item 3).
    test_configs: Mutex<HashMap<String, Value>>,
    /// One-shot children alive or admitted (an impact base child,
    /// agent-tasks B2 §10.6 step 3): each holds one place of the children
    /// bound, so the bound (and with it `--total-budget`) is never
    /// oversubscribed.
    oneshots: AtomicUsize,
}

/// A one-shot child's place in the children bound, released on drop.
pub struct OneShotSlot<'a> {
    shared: &'a Shared,
}

impl Drop for OneShotSlot<'_> {
    fn drop(&mut self) {
        self.shared.oneshots.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What admitting a one-shot child does now (a pure rule, so it is tested
/// apart): admit it, end an idle engine child first, or wait.
#[derive(Debug, PartialEq, Eq)]
pub enum Admit {
    Now,
    Evict,
    Wait,
}

/// The admission rule: `live` engine children (of which `idle` have nothing
/// to do), `oneshots` one-shot children, `max` the bound.
#[must_use]
pub fn admit_rule(live: usize, idle: usize, oneshots: usize, max: usize) -> Admit {
    if live + oneshots < max {
        Admit::Now
    } else if idle > 0 {
        Admit::Evict
    } else {
        Admit::Wait
    }
}

fn log(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "al-sem: engine pool: {line}");
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// An id as the in-flight set holds it (its JSON, so `1` and `"1"` differ).
fn id_key(id: &Value) -> String {
    id.to_string()
}

impl Shared {
    /// A finished request: its id leaves the in-flight set, then its frame
    /// goes out.
    fn finish(&self, id: &Value, frame: &[u8]) {
        self.forget(id);
        self.transport.send(frame);
    }

    /// A request that leaves the pool.
    fn forget(&self, id: &Value) {
        self.in_flight
            .lock()
            .expect("in flight")
            .remove(&id_key(id));
        self.cancels.lock().expect("cancels").remove(&id_key(id));
    }

    /// A request that ends cancelled: it leaves the pool, and the
    /// transport says what the client gets.
    fn end_cancelled(&self, id: &Value, frame: Option<&[u8]>) {
        self.forget(id);
        self.transport.cancelled(id, frame);
    }

    fn send_value(&self, msg: &Value) {
        match encode_frame(msg) {
            Ok(f) => self.transport.send(&f),
            Err(e) => log(&format!("a response does not encode: {e}")),
        }
    }

    fn finish_value(&self, id: &Value, msg: &Value) {
        match encode_frame(msg) {
            Ok(f) => self.finish(id, &f),
            Err(e) => {
                log(&format!("a response does not encode: {e}"));
                self.forget(id);
            }
        }
    }
}

/// The engine children of one front end and their workers.
pub struct Pool {
    shared: Arc<Shared>,
    workers: Mutex<HashMap<Key, Worker>>,
}

impl Pool {
    /// A pool for `cfg` answering through `transport`; nothing is started
    /// until the first call.
    #[must_use]
    pub fn new(cfg: PoolConfig, transport: Arc<dyn Transport>) -> Pool {
        let children = ChildConfig {
            max_children: cfg.children.max_children.max(1),
            ..cfg.children
        };
        Pool {
            shared: Arc::new(Shared {
                transport,
                sink: cfg.sink,
                decide: cfg.decide,
                program: cfg.program,
                child_env: cfg.child_env,
                in_flight: Mutex::new(HashSet::new()),
                cancels: Mutex::new(HashMap::new()),
                closing: AtomicBool::new(false),
                children,
                test_universes: Mutex::new(HashMap::new()),
                test_configs: Mutex::new(HashMap::new()),
                oneshots: AtomicUsize::new(0),
            }),
            workers: Mutex::new(HashMap::new()),
        }
    }

    fn workers(&self) -> MutexGuard<'_, HashMap<Key, Worker>> {
        self.workers.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The output folder.
    #[must_use]
    pub fn sink(&self) -> &OutputSink {
        &self.shared.sink
    }

    /// The children's configuration.
    #[must_use]
    pub fn children(&self) -> &ChildConfig {
        &self.shared.children
    }

    /// The `alsem` binary the children run.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.shared.program
    }

    /// Whether a call with this id is queued or running.
    #[must_use]
    pub fn in_flight(&self, id: &Value) -> bool {
        self.shared
            .in_flight
            .lock()
            .expect("in flight")
            .contains(&id_key(id))
    }

    /// Register composite call `id` and its cancel flag (for
    /// [`Self::run_tests`], [`Self::run_impact`]). In the reader loop, before
    /// the call gets a thread: the next message may cancel it or use its id
    /// again (ENG-920).
    pub fn register(&self, id: &Value) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.shared
            .in_flight
            .lock()
            .expect("in flight")
            .insert(id_key(id));
        self.shared
            .cancels
            .lock()
            .expect("cancels")
            .insert(id_key(id), Arc::clone(&cancel));
        cancel
    }

    /// Take [`Self::register`] back: the call did not start.
    pub fn unregister(&self, id: &Value) {
        self.shared.forget(id);
    }

    /// Cancel call `id`: a queued call is dropped, a running one is sent
    /// `session/cancel`; either way the transport's
    /// [`Transport::cancelled`] ends it. `false`: no such call.
    pub fn cancel(&self, id: &Value) -> bool {
        match self
            .shared
            .cancels
            .lock()
            .expect("cancels")
            .get(&id_key(id))
        {
            Some(flag) => {
                flag.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// Tell every running child the paths `map` gives for its workspace
    /// (`session/notifyChanged`); a workspace `map` gives nothing is not
    /// told. Starts nothing.
    pub fn notify_changed(&self, map: &dyn Fn(&Path) -> Vec<PathBuf>) {
        for (key, w) in self.workers().iter() {
            let paths = map(Path::new(&key.0));
            if !paths.is_empty() {
                let _ = w.tx.send(Job::Notify(paths));
            }
        }
    }

    /// Hand `request` (call `id`) to its engine's worker, or answer it here
    /// (`busy`, a stopped worker).
    pub fn submit(&self, id: Value, request: Request) {
        if let Err(Refused { universe, message }) = self.enqueue(id.clone(), request, None, None) {
            let envelope = json!({
                "kind": "failed",
                "revision": null,
                "outcome": FailedOutcome::Busy.as_str(),
                "message": message,
                "universe": universe.as_str(),
            });
            let shared = &self.shared;
            shared.send_value(&shared.transport.response(&id, &envelope, true, None));
        }
    }

    /// A request that needs several engine children (agent-tasks design
    /// §1.2 M0-6: impact with tests, tests with the production root
    /// resolution, the impact base), run as a sequence of plain
    /// sub-requests, each part's outcome in order. The caller runs it off
    /// its reader loop (it blocks until the last part ends).
    ///
    /// **A part never holds one child while waiting for another child's
    /// admission**: a part is admitted only after the previous one has been
    /// answered, so its child is idle (released) by then; admission never
    /// waits. A part that cannot be admitted (every child busy, at the
    /// `--max-children` bound) is [`SubOutcome::NotComputed`] with the
    /// reason, and the remaining parts still run. A part admitted to a busy
    /// engine waits in that engine's own queue, holding no other.
    ///
    /// **Cancellation reaches every part** (milestone C item 2): when the
    /// composite's own id `id` is registered with a cancel flag
    /// ([`Self::register`]), each part is queued with THAT flag, so a
    /// client's cancel of `id` drops a queued part, sends `session/cancel` to
    /// a running one, and every part after it is not run
    /// ([`SubOutcome::NotComputed`] `cancelled`).
    pub fn run_composite(&self, id: &Value, parts: Vec<CommandCall>) -> Vec<SubOutcome> {
        let parent = self
            .shared
            .cancels
            .lock()
            .expect("cancels")
            .get(&id_key(id))
            .cloned();
        let cancelled = || parent.as_ref().is_some_and(|f| f.load(Ordering::SeqCst));
        let mut out = Vec::with_capacity(parts.len());
        for (i, call) in parts.into_iter().enumerate() {
            if cancelled() {
                out.push(SubOutcome::NotComputed("cancelled".into()));
                continue;
            }
            let universe = call.universe;
            let (tx, rx) = channel::<Vec<u8>>();
            let sub_id = json!(format!("{}#{i}", id_key(id)));
            let request = Request::Command {
                call,
                progress: None,
            };
            if let Err(r) = self.enqueue(sub_id, request, Some(tx), parent.clone()) {
                out.push(SubOutcome::NotComputed(format!(
                    "the {} engine could not start: {}",
                    universe.as_str(),
                    r.message
                )));
                continue;
            }
            out.push(match rx.recv() {
                Ok(frame) if frame.is_empty() => {
                    SubOutcome::NotComputed("cancelled while queued".into())
                }
                // Stopped by the child (`session/cancel`): not an answer.
                Ok(_) if cancelled() => SubOutcome::NotComputed("cancelled".into()),
                Ok(frame) => match serde_json::from_slice(&frame) {
                    Ok(v) => SubOutcome::Answered(v),
                    Err(e) => SubOutcome::NotComputed(format!("the answer does not decode: {e}")),
                },
                Err(_) => SubOutcome::NotComputed("the engine's worker has stopped".into()),
            });
        }
        out
    }

    /// `alsem_tests` (agent-tasks design §4.3, §4.7): the answer's parts as a
    /// composite request, one part at a time, so a part never holds one child
    /// while waiting for another. The roots part runs on the production
    /// engine; each test app's select part on a test-universe engine (keyed by
    /// the test app's folder, universe `tests`, opened with the descriptor
    /// registered here), started on its first part; the workspace's own tests
    /// on the production engine (its sited graph). The answer is computed by
    /// `alsem tests` itself in a compose child that asks here for each part
    /// (TLS-253, `engine::compose`), so its stdout is `alsem tests`' bytes and
    /// a child that dies is an error answer for this call alone; the envelope
    /// carries the revision vector (`revisions`: the production revision and
    /// each test universe's). `cancel` is the call's own flag from
    /// [`Self::register`]: `Pool::cancel(id)` sets it, and `run_composite`
    /// queues every part with it.
    pub fn run_tests(&self, id: &Value, call: &tools::TestsCall, cancel: &Arc<AtomicBool>) {
        use crate::engine::test_select::run::Target;
        let shared = &self.shared;
        let started = Instant::now();
        let mut production_rev = Value::Null;
        let mut test_revs: Vec<Value> = Vec::new();
        let mut parts_fresh = PartsFreshness::default();
        let mut run = |t: Target<'_>,
                       argv: Vec<String>,
                       stdin: Option<String>|
         -> Result<Value, String> {
            let base = &call.command;
            let roots = matches!(t, Target::Production);
            let (workspace, universe, key) = match t {
                Target::Production => (base.workspace.clone(), base.universe, None),
                Target::Tests(u) if u.is_workspace() => (
                    base.workspace.clone(),
                    base.universe,
                    Some("workspace".to_string()),
                ),
                Target::Tests(u) => {
                    let ws = u.test_root.to_string_lossy().into_owned();
                    shared
                        .test_universes
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(ws.clone(), u.clone());
                    (ws, Universe::Tests, Some(u.key()))
                }
            };
            let part = CommandCall {
                tool: base.tool,
                workspace: workspace.clone(),
                universe,
                freshness: base.freshness,
                argv,
                diff_text: stdin,
                out: None,
                max_inline_bytes: Some(crate::wire::MAX_INLINE_BYTES as u64),
                always_file: false,
                client_budget_chars: None,
            };
            let frame = match self.run_composite(id, vec![part]).pop() {
                Some(SubOutcome::Answered(f)) => f,
                Some(SubOutcome::NotComputed(m)) => return Err(m),
                None => return Err("the part was not run".into()),
            };
            parts_fresh.note_engine_stderr(&frame);
            let (head, stdout) = part_answer(&frame)?;
            parts_fresh.note(&head);
            let rev = json!({"workspace": workspace, "universe": key.unwrap_or_else(|| universe.as_str().to_string()),
                             "revision": head.get("revision").cloned().unwrap_or(Value::Null)});
            let v: Value = serde_json::from_str(&stdout)
                .map_err(|e| format!("a tests part is no JSON: {e}"))?;
            if roots {
                production_rev = rev;
                self.record_test_scope(&workspace, &v["scope"]);
            } else {
                test_revs.push(rev);
            }
            Ok(v)
        };
        // TLS-253: the answer is computed by `alsem tests` itself in a child
        // that asks for each part here; a panic there ends that child only.
        let rendered = crate::engine::compose::run_child(
            &shared.program,
            &shared.child_env,
            &call.command.argv,
            call.command.diff_text.as_deref(),
            None,
            cancel,
            crate::engine::compose::Serve {
                part: &mut run,
                base: None,
                stamp: &|| None,
            },
        );
        let compute_ms = started.elapsed().as_millis() as u64;
        let mut envelope = match rendered {
            Ok(mut r) => {
                // §6.3 (F36): what the exit code means.
                let cli_outcome = crate::engine::result_header::outcome_of_answer(
                    r.exit,
                    Some(&r.summary),
                    Some(&r.text),
                    &[],
                );
                let mut summary = std::mem::take(&mut r.summary);
                let inline = crate::wire::clamp_inline(call.command.max_inline_bytes);
                let over_budget =
                    over_client_budget(&r.text, None, call.command.client_budget_chars);
                let stdout = if (r.text.len() > inline || over_budget) && shared.sink.writable() {
                    match shared.sink.write_new(
                        "tests",
                        extension(&call.command.argv),
                        r.text.as_bytes(),
                    ) {
                        Ok(p) => Stdout::File(SpillFile::of(
                            p.to_string_lossy().into_owned(),
                            r.text.as_bytes(),
                        )),
                        Err(_) => Stdout::Text(r.text),
                    }
                } else {
                    Stdout::Text(r.text)
                };
                match place_stdout(shared, &call.command, stdout, false) {
                    Ok((stdout, _)) => {
                        let mut e = json!({
                            "kind": "cli", "exitCode": r.exit, "stderr": [],
                            "stale": false, "changedPaths": [], "changedPathsTruncated": false,
                            "lineBase": crate::engine::line_base::LINE_BASE,
                            "outcome": cli_outcome,
                        });
                        match stdout {
                            Stdout::Text(t) => {
                                // Round 2 G12: a large inline JSON answer
                                // gets the summary too.
                                if call.json && inline_needs_summary(&t) {
                                    e["summary"] = inline_summary(summary);
                                }
                                e["stdoutText"] = json!(t)
                            }
                            Stdout::File(f) => {
                                // §5.2: the summary and its result index.
                                place_index(shared, call.command.tool, &f, &mut summary);
                                e["summary"] = bounded_summary(summary);
                                e["stdoutFile"] = serde_json::to_value(f).unwrap_or(Value::Null)
                            }
                        }
                        e
                    }
                    Err((o, m)) => json!({"kind": "failed", "outcome": o, "message": m}),
                }
            }
            Err(m) => {
                json!({"kind": "failed", "outcome": FailedOutcome::EngineError, "message": m})
            }
        };
        envelope["revision"] = production_rev["revision"].clone();
        envelope["revisions"] = json!({"production": production_rev, "tests": test_revs});
        envelope["universe"] = json!(call.command.universe.as_str());
        parts_fresh.apply(&mut envelope, call.command.freshness);
        envelope["timing"] = json!({"computeMs": compute_ms});
        let is_error = envelope["kind"] == "failed";
        let output = match (&envelope.get("stdoutText"), call.json) {
            (Some(Value::String(t)), true) => serde_json::from_str(t).ok(),
            _ => None,
        };
        let msg = shared.transport.response(id, &envelope, is_error, output);
        if cancel.load(Ordering::SeqCst) {
            // Cancelled by the client: the transport says what it gets (MCP:
            // nothing).
            shared.end_cancelled(id, Some(&encode_or_log(&msg)));
        } else {
            shared.finish(id, &encode_or_log(&msg));
        }
    }

    /// `alsem_impact` (agent-tasks design §8.4): `alsem impact` itself runs
    /// in a compose child (TLS-253, `engine::compose`): it resolves the
    /// comparison tuple (`base`: git, read only) and asks here for the parts
    /// as a composite request, one at a time: the main part and the up part
    /// on the production engine (the up part reads its sited graph), then
    /// the tests' select parts on the test engines, as `alsem_tests` runs
    /// them, and the base side's one-shot part. A part that fails or is not
    /// admitted is reported `not computed` in the answer (B-10); the rest
    /// stands. Its stdout is `alsem impact`'s bytes (the tuple's inputs
    /// stamp is the main part's revision, sent with each part's answer; a
    /// one-shot CLI run has none). A child that dies is an error answer for
    /// this call alone. Over the inline cap or the client's budget the answer
    /// goes to a file with its summary. `cancel`: as [`Self::run_tests`]'.
    pub fn run_impact(&self, id: &Value, call: &tools::ImpactCall, cancel: &Arc<AtomicBool>) {
        use crate::engine::test_select::run::Target;
        let shared = &self.shared;
        let started = Instant::now();
        let main_rev = std::cell::RefCell::new(Value::Null);
        let mut part_revs: Vec<Value> = Vec::new();
        let mut parts_fresh = PartsFreshness::default();
        let rendered = {
            {
                let mut run = |t: Target<'_>,
                               argv: Vec<String>,
                               stdin: Option<String>|
                 -> Result<Value, String> {
                    let base = &call.command;
                    let main = argv.iter().any(|a| a == "main");
                    let (workspace, universe, key) = match t {
                        Target::Production => (base.workspace.clone(), base.universe, None),
                        Target::Tests(u) if u.is_workspace() => (
                            base.workspace.clone(),
                            base.universe,
                            Some("workspace".to_string()),
                        ),
                        Target::Tests(u) => {
                            let ws = u.test_root.to_string_lossy().into_owned();
                            shared
                                .test_universes
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .insert(ws.clone(), u.clone());
                            (ws, Universe::Tests, Some(u.key()))
                        }
                    };
                    let part = CommandCall {
                        tool: base.tool,
                        workspace: workspace.clone(),
                        universe,
                        freshness: base.freshness,
                        argv: argv.clone(),
                        diff_text: stdin,
                        out: None,
                        max_inline_bytes: Some(crate::wire::MAX_INLINE_BYTES as u64),
                        always_file: false,
                        client_budget_chars: None,
                    };
                    let part_started = Instant::now();
                    let frame = match self.run_composite(id, vec![part]).pop() {
                        Some(SubOutcome::Answered(f)) => f,
                        Some(SubOutcome::NotComputed(m)) => return Err(m),
                        None => return Err("the part was not run".into()),
                    };
                    parts_fresh.note_engine_stderr(&frame);
                    let (head, stdout) = part_answer(&frame)?;
                    parts_fresh.note(&head);
                    // Each part's wall time and the engine's own timing: where
                    // an answer's time went.
                    let rev = json!({"workspace": workspace,
                                     "universe": key.unwrap_or_else(|| universe.as_str().to_string()),
                                     "part": argv.get(2).cloned().unwrap_or_default(),
                                     "ms": part_started.elapsed().as_millis() as u64,
                                     "timing": head.get("timing").cloned().unwrap_or(Value::Null),
                                     "revision": head.get("revision").cloned().unwrap_or(Value::Null)});
                    let v: Value = serde_json::from_str(&stdout)
                        .map_err(|e| format!("an impact part is no JSON: {e}"))?;
                    if main && matches!(t, Target::Production) {
                        *main_rev.borrow_mut() = rev.clone();
                        self.record_test_scope(&workspace, &v["scope"]);
                    }
                    part_revs.push(rev);
                    Ok(v)
                };
                let stamp = || {
                    main_rev.borrow()["revision"]["inputsStamp"]
                        .as_str()
                        .map(str::to_string)
                };
                // The base side (B2): a one-shot child admitted under the
                // children bound, run after the production parts.
                let base_cancel = Arc::clone(cancel);
                let base_rev = std::cell::RefCell::new(Value::Null);
                let mut base = |argv: Vec<String>, stdin: String| {
                    let waited = Instant::now();
                    let slot = self.admit_oneshot(base_admit_wait(), &base_cancel)?;
                    let admitted_ms = waited.elapsed().as_millis() as u64;
                    let ran = run_oneshot(
                        &shared.program,
                        &shared.child_env,
                        &argv,
                        &stdin,
                        &base_cancel,
                    );
                    drop(slot);
                    *base_rev.borrow_mut() = json!({"part": "base", "admitWaitMs": admitted_ms,
                        "ms": waited.elapsed().as_millis() as u64 - admitted_ms,
                        "peakRssKiB": ran.as_ref().ok().map(|r| r.1)});
                    ran.map(|r| r.0)
                };
                // TLS-253: the answer (the comparison, the base side, the
                // delta, the render) is computed by `alsem impact` itself in
                // a child that asks for each part and the base here; a panic
                // there ends that child only.
                // Where the CLI makes its base copies (sol r2: the call's
                // folder there is removed here, so a killed child leaves none);
                // only a call with a base makes one (sol and Fable r3).
                let with_base = call.command.argv.iter().any(|a| a.starts_with("--base="));
                let scratch = crate::engine::impact::before::scratch_for(
                    crate::engine::impact::cache::Cache::default_dir()
                        .map(|d| crate::engine::impact::cache::Cache::new(d, Default::default()))
                        .as_ref(),
                );
                let r = crate::engine::compose::run_child(
                    &shared.program,
                    &shared.child_env,
                    &call.command.argv,
                    call.command.diff_text.as_deref(),
                    with_base.then_some(scratch.as_path()),
                    cancel,
                    crate::engine::compose::Serve {
                        part: &mut run,
                        base: Some(&mut base),
                        stamp: &stamp,
                    },
                );
                let b = base_rev.into_inner();
                if !b.is_null() {
                    part_revs.push(b);
                }
                r
            }
        };
        let compute_ms = started.elapsed().as_millis() as u64;
        let mut envelope = match rendered {
            Ok(r) => {
                let inline = crate::wire::clamp_inline(call.command.max_inline_bytes);
                let over_budget =
                    over_client_budget(&r.text, None, call.command.client_budget_chars);
                let stdout = if (r.text.len() > inline || over_budget) && shared.sink.writable() {
                    match shared.sink.write_new(
                        "impact",
                        extension(&call.command.argv),
                        r.text.as_bytes(),
                    ) {
                        Ok(p) => Stdout::File(SpillFile::of(
                            p.to_string_lossy().into_owned(),
                            r.text.as_bytes(),
                        )),
                        Err(_) => Stdout::Text(r.text),
                    }
                } else {
                    Stdout::Text(r.text)
                };
                match place_stdout(shared, &call.command, stdout, false) {
                    Ok((stdout, _)) => {
                        // §6.3 (F36): the renderer's outcome.
                        let mut e = json!({
                            "kind": "cli", "exitCode": r.exit, "stderr": [],
                            "stale": false, "changedPaths": [], "changedPathsTruncated": false,
                            "lineBase": crate::engine::line_base::LINE_BASE,
                            "outcome": r.outcome,
                        });
                        match stdout {
                            Stdout::Text(t) => {
                                // Round 2 G12: a large inline JSON answer
                                // gets the summary too.
                                if flag_value(&call.command.argv, "format") == Some("json")
                                    && inline_needs_summary(&t)
                                {
                                    e["summary"] = inline_summary(r.summary);
                                }
                                e["stdoutText"] = json!(t)
                            }
                            Stdout::File(f) => {
                                // §5.2: the summary and its result index.
                                let mut summary = r.summary;
                                place_index(shared, call.command.tool, &f, &mut summary);
                                e["summary"] = bounded_summary(summary);
                                e["stdoutFile"] = serde_json::to_value(f).unwrap_or(Value::Null);
                            }
                        }
                        e
                    }
                    Err((o, m)) => json!({"kind": "failed", "outcome": o, "message": m}),
                }
            }
            Err(m) => {
                json!({"kind": "failed", "outcome": FailedOutcome::EngineError, "message": m})
            }
        };
        let main_rev = main_rev.into_inner();
        envelope["revision"] = main_rev["revision"].clone();
        envelope["revisions"] = json!({"production": main_rev, "parts": part_revs});
        envelope["universe"] = json!(call.command.universe.as_str());
        parts_fresh.apply(&mut envelope, call.command.freshness);
        envelope["timing"] = json!({"computeMs": compute_ms});
        let is_error = envelope["kind"] == "failed";
        let output = match (&envelope.get("stdoutText"), call.json) {
            (Some(Value::String(t)), true) => serde_json::from_str(t).ok(),
            _ => None,
        };
        let msg = shared.transport.response(id, &envelope, is_error, output);
        if cancel.load(Ordering::SeqCst) {
            shared.end_cancelled(id, Some(&encode_or_log(&msg)));
        } else {
            shared.finish(id, &encode_or_log(&msg));
        }
    }

    /// A tests answer's roots part discovered `scope` for `workspace`
    /// (milestone C item 3): record what `.al-sem.json` `testApps` said, for
    /// `alsem_status`'s `test-config` check, and drop what an earlier
    /// discovery left that this one no longer has: the descriptor of each
    /// test universe of this workspace whose test app is out of the scope,
    /// and its engine child when idle (it would hold a child slot until the
    /// least-recently-used eviction reached it).
    fn record_test_scope(&self, workspace: &str, scope: &Value) {
        let shared = &self.shared;
        shared
            .test_configs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(workspace.to_string(), scope["testConfig"].clone());
        let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let production = abs(Path::new(workspace));
        let in_scope: HashSet<PathBuf> = scope["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["root"].as_str())
            .map(|r| abs(Path::new(r)))
            .collect();
        let dropped: Vec<String> = {
            let mut unis = shared
                .test_universes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let gone: Vec<String> = unis
                .iter()
                .filter(|(_, u)| {
                    u.production_root == production && !in_scope.contains(&u.test_root)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for k in &gone {
                unis.remove(k);
            }
            gone
        };
        if dropped.is_empty() {
            return;
        }
        let workers = self.workers();
        for root in dropped {
            if let Some(w) = workers.get(&(root, Universe::Tests))
                && w.pending.load(Ordering::SeqCst) == 0
            {
                // As the children bound retires one: marked gone at once.
                w.snapshot.lock().expect("snapshot").hello = None;
                let _ = w.tx.send(Job::Retire);
            }
        }
    }

    /// Queue `request` on its engine's worker, after the children bound;
    /// with `reply`, the answer frame goes there instead of the transport.
    /// With `cancel`, the call shares that flag (a composite's part, its
    /// parent's flag); otherwise it gets one of its own.
    fn enqueue(
        &self,
        id: Value,
        request: Request,
        reply: Option<Sender<Vec<u8>>>,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<(), Refused> {
        let shared = &self.shared;
        let cancel = cancel.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let (key, job) = match request {
            Request::Refresh(c) => {
                let key = (c.workspace.clone().unwrap_or_default(), c.universe);
                (
                    key,
                    Job::Refresh {
                        id: id.clone(),
                        call: c,
                        cancel: Arc::clone(&cancel),
                    },
                )
            }
            Request::Command { call, progress } => (
                (call.workspace.clone(), call.universe),
                Job::Command {
                    id: id.clone(),
                    call,
                    progress,
                    queued: Instant::now(),
                    cancel: Arc::clone(&cancel),
                    reply,
                },
            ),
        };
        let mut workers = self.workers();
        // The children bound (design §7 `--max-children`): a call for an
        // engine with no child while the bound is reached ends the least
        // recently used idle child; when every child is busy it is `busy`.
        // A worker with calls queued is about to have a child, if it has none.
        let running = |w: &Worker| {
            w.pending.load(Ordering::SeqCst) > 0
                || w.snapshot.lock().expect("snapshot").hello.is_some()
        };
        let has_child = workers.get(&key).is_some_and(running);
        if !has_child {
            let live: Vec<&Key> = workers
                .iter()
                .filter(|(k, w)| **k != key && running(w))
                .map(|(k, _)| k)
                .collect();
            let oneshots = shared.oneshots.load(Ordering::SeqCst);
            if live.len() + oneshots >= shared.children.max_children {
                let idle = live
                    .iter()
                    .filter(|k| workers[**k].pending.load(Ordering::SeqCst) == 0)
                    .min_by_key(|k| workers[**k].last_used)
                    .map(|k| (*k).clone());
                match idle {
                    Some(k) => {
                        let w = workers.get(&k).expect("a live worker");
                        // Marked gone at once: the worker publishes on retiring.
                        w.snapshot.lock().expect("snapshot").hello = None;
                        let _ = w.tx.send(Job::Retire);
                    }
                    None => {
                        return Err(Refused {
                            universe: key.1,
                            message: if oneshots == 0 {
                                format!(
                                    "{} engine children are running (--max-children) and none is idle \
                                     (max-children {})",
                                    shared.children.max_children, shared.children.max_children
                                )
                            } else {
                                format!(
                                    "{} engine children and {oneshots} one-shot children (an impact \
                                     base build) are running (--max-children) and none is idle \
                                     (max-children {})",
                                    live.len(),
                                    shared.children.max_children
                                )
                            },
                        });
                    }
                }
            }
        }
        let worker = workers
            .entry(key.clone())
            .or_insert_with(|| spawn_worker(shared, &key));
        worker.last_used = Instant::now();
        if worker.pending.load(Ordering::SeqCst) >= WORKER_QUEUE_DEPTH {
            return Err(Refused {
                universe: key.1,
                message: format!("{WORKER_QUEUE_DEPTH} requests already queued for this engine"),
            });
        }
        shared
            .in_flight
            .lock()
            .expect("in flight")
            .insert(id_key(&id));
        shared
            .cancels
            .lock()
            .expect("cancels")
            .insert(id_key(&id), cancel);
        worker.pending.fetch_add(1, Ordering::SeqCst);
        if let Job::Refresh { call, .. } = &job {
            worker.snapshot.lock().expect("snapshot").refresh = RefreshTrack {
                state: Some("queued"),
                wait: call.wait,
                queued_unix_ms: Some(now_unix_ms()),
                ..RefreshTrack::default()
            };
        }
        if let Err(std::sync::mpsc::SendError(job)) = worker.tx.send(job) {
            worker.pending.fetch_sub(1, Ordering::SeqCst);
            if matches!(job, Job::Command { reply: Some(_), .. }) {
                // A composite's part: its coordinator hears it from the
                // dropped reply channel.
                shared.forget(&id);
            } else {
                shared.finish_value(
                    &id,
                    &error(
                        &id,
                        codes::INTERNAL_ERROR,
                        "the engine's worker has stopped",
                    ),
                );
            }
        }
        Ok(())
    }

    /// Admit a one-shot child (agent-tasks B2 §10.6 step 3, owner: no
    /// oversubscription): a place in the children bound when one is free;
    /// else the least recently used idle engine child ends (a test
    /// universe's before a production one) and its place is taken; else wait
    /// for one to become idle, up to `wait`, then refuse with the reason. The
    /// place is held until the returned slot drops.
    pub fn admit_oneshot(
        &self,
        wait: Duration,
        cancel: &AtomicBool,
    ) -> Result<OneShotSlot<'_>, String> {
        let shared = &*self.shared;
        let started = Instant::now();
        loop {
            {
                let workers = self.workers();
                let running = |w: &Worker| {
                    w.pending.load(Ordering::SeqCst) > 0
                        || w.snapshot.lock().expect("snapshot").hello.is_some()
                };
                let live: Vec<(&Key, &Worker)> =
                    workers.iter().filter(|(_, w)| running(w)).collect();
                let idle: Vec<&(&Key, &Worker)> = live
                    .iter()
                    .filter(|(_, w)| w.pending.load(Ordering::SeqCst) == 0)
                    .collect();
                // The count and the reservation under one lock of the
                // workers, as `enqueue` counts.
                match admit_rule(
                    live.len(),
                    idle.len(),
                    shared.oneshots.load(Ordering::SeqCst),
                    shared.children.max_children,
                ) {
                    Admit::Now => {
                        shared.oneshots.fetch_add(1, Ordering::SeqCst);
                        return Ok(OneShotSlot { shared });
                    }
                    Admit::Evict => {
                        if let Some((_, w)) = idle
                            .iter()
                            .min_by_key(|(k, w)| (k.1 != Universe::Tests, w.last_used))
                        {
                            w.snapshot.lock().expect("snapshot").hello = None;
                            let _ = w.tx.send(Job::Retire);
                        }
                        continue;
                    }
                    Admit::Wait => {}
                }
            }
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled while waiting for an engine child's place".into());
            }
            if started.elapsed() >= wait {
                let live = self
                    .workers()
                    .values()
                    .filter(|w| w.snapshot.lock().expect("snapshot").hello.is_some())
                    .count();
                return Err(format!(
                    "base not built: {live} engine and {} one-shot children hold every place of the children bound (max-children {}) and none became idle within {} ms; retry when the engines are idle, or stop one",
                    shared.oneshots.load(Ordering::SeqCst),
                    shared.children.max_children,
                    wait.as_millis()
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The input descriptor (agent-tasks design §1.2 M0-6) the worker of
    /// `(workspace, universe)` published for its child's revision, if any:
    /// read from the worker's snapshot, never through its busy front end.
    #[must_use]
    pub fn descriptor(&self, workspace: &str, universe: Universe) -> Option<Arc<Value>> {
        let workers = self.workers();
        let w = workers.get(&(workspace.to_string(), universe))?;
        let s = w.snapshot.lock().expect("snapshot");
        s.descriptor.as_ref().map(|(_, d)| Arc::clone(d))
    }

    /// Every engine (or the one `call` names), from the workers' published
    /// snapshots; starts nothing.
    #[must_use]
    pub fn engines(&self, call: &EngineCall) -> Vec<Value> {
        self.engine_rows(call)
            .into_iter()
            .map(|r| r.details)
            .collect()
    }

    /// [`Self::engines`] with each engine's key and published input
    /// descriptor (`alsem_status`'s freshness check reads it), sorted by
    /// workspace and universe.
    #[must_use]
    pub fn engine_rows(&self, call: &EngineCall) -> Vec<EngineRow> {
        let workers = self.workers();
        let mut engines: Vec<EngineRow> = workers
            .iter()
            .filter(|(k, _)| {
                call.workspace
                    .as_ref()
                    .is_none_or(|w| *w == k.0 && call.universe == k.1)
            })
            .map(|(k, w)| {
                let s = w.snapshot.lock().expect("snapshot");
                let details = json!({
                    "workspace": k.0,
                    "universe": k.1.as_str(),
                    "queued": w.pending.load(Ordering::SeqCst),
                    "running": s.running_tool,
                    "started": s.started,
                    "freshness": freshness(&s, Instant::now()),
                    "engine": s.hello.as_ref().map(|h| json!({
                        "pid": h.pid,
                        "engineInstanceId": h.engine_instance_id,
                        "alsemVersion": h.alsem_version,
                        "protocol": h.protocol,
                        "grammarSha": h.grammar_sha,
                    })),
                    "child": s.child.as_ref().map(|c| json!({
                        "asks": c.asks,
                        "workspaceReads": c.workspace_reads,
                        "revision": c.revision,
                        // The revision's answers and the one-shot ones
                        // (`fills.answered`, `fills.oneShot`).
                        "fills": c.fills,
                        "memory": c.memory,
                        "idleTimeoutSecs": c.idle_timeout_secs,
                        "lowMem": c.low_mem,
                    })),
                    "spawns": s.spawns,
                    "deaths": s.deaths,
                    "retired": s.retired,
                    "completed": s.completed,
                    "backoffMs": s.backoff_ms,
                    "lastFailure": s.last_failure.as_ref().map(|(o, m)| json!({"outcome": o.as_str(), "message": m})),
                    "stderrTail": s.stderr_tail,
                    "refresh": s.refresh.json(),
                });
                EngineRow {
                    workspace: k.0.clone(),
                    universe: k.1,
                    details,
                    descriptor: s.descriptor.as_ref().map(|(_, d)| Arc::clone(d)),
                    test_config: (k.1 != Universe::Tests)
                        .then(|| {
                            self.shared
                                .test_configs
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .get(&k.0)
                                .cloned()
                        })
                        .flatten(),
                }
            })
            .collect();
        engines.sort_by(|a, b| {
            (a.workspace.as_str(), a.universe.as_str())
                .cmp(&(b.workspace.as_str(), b.universe.as_str()))
        });
        engines
    }

    /// End the pool: queued calls are dropped unanswered; with
    /// `cancel_running` each running call is cancelled first (else it
    /// finishes and is answered); then every engine child is shut down.
    pub fn shutdown(&self, cancel_running: bool) {
        self.shared.closing.store(true, Ordering::SeqCst);
        if cancel_running {
            for flag in self.shared.cancels.lock().expect("cancels").values() {
                flag.store(true, Ordering::SeqCst);
            }
        }
        let drained: Vec<Worker> = self.workers().drain().map(|(_, w)| w).collect();
        for w in drained {
            drop(w.tx);
            let _ = w.thread.join();
        }
    }
}

fn spawn_worker(shared: &Arc<Shared>, key: &Key) -> Worker {
    let (tx, rx) = channel::<Job>();
    let pending = Arc::new(AtomicUsize::new(0));
    let snapshot = Arc::new(Mutex::new(Snapshot::default()));
    let thread = {
        let shared = Arc::clone(shared);
        let pending = Arc::clone(&pending);
        let snapshot = Arc::clone(&snapshot);
        let key = key.clone();
        std::thread::Builder::new()
            .name(format!("alsem-engine-{}", key.1.as_str()))
            .spawn(move || work(&shared, &key, &rx, &pending, &snapshot))
            .expect("spawn a worker thread")
    };
    Worker {
        tx,
        pending,
        snapshot,
        thread,
        last_used: Instant::now(),
    }
}

/// A worker: one engine front end, its jobs one at a time.
fn work(
    shared: &Shared,
    key: &Key,
    rx: &Receiver<Job>,
    pending: &AtomicUsize,
    snapshot: &Mutex<Snapshot>,
) {
    let mut cfg = FrontConfig::new(&shared.program, &key.0);
    cfg.env.clone_from(&shared.child_env);
    // The child enforces its universe (an ask of the other is refused).
    cfg.universe = match key.1 {
        Universe::CrossApp => crate::engine::host::Universe::CrossApp,
        Universe::SingleApp => crate::engine::host::Universe::SingleApp,
        Universe::Tests => crate::engine::host::Universe::Tests,
    };
    if key.1 == Universe::Tests {
        cfg.test_universe = shared
            .test_universes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key.0)
            .cloned();
    }
    // Its memory budget (its share of --total-budget) and idle timeout. A
    // test universe is a cross-app program (graph-only): the cross-app share.
    let budget = match key.1 {
        Universe::CrossApp | Universe::Tests => shared.children.budgets.0,
        Universe::SingleApp => shared.children.budgets.1,
    };
    cfg.args.extend([
        "--memory-budget".into(),
        budget.to_string().into(),
        "--idle-timeout".into(),
        shared.children.idle_timeout_secs.to_string().into(),
    ]);
    if shared.children.low_mem {
        cfg.args.push("--low-mem".into());
    }
    let mut front = match EngineFront::new(cfg) {
        Ok(f) => Some(f),
        Err(e) => {
            log(&format!("engine front end for '{}': {e}", key.0));
            None
        }
    };
    while let Ok(job) = rx.recv() {
        if let Job::Retire = job {
            if let Some(front) = front.as_mut() {
                front.shutdown();
                publish(front, snapshot, false);
            }
            continue;
        }
        if let Job::Notify(paths) = job {
            if let (false, Some(front)) = (shared.closing.load(Ordering::SeqCst), front.as_mut())
                && let Err(e) = front.notify_changed_if_running(paths)
            {
                log(&format!("session/notifyChanged for '{}': {e}", key.0));
            }
            continue;
        }
        if shared.closing.load(Ordering::SeqCst) {
            pending.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        match job {
            Job::Retire | Job::Notify(_) => unreachable!("handled above"),
            // Cancelled while queued: dropped.
            Job::Command {
                id,
                cancel,
                reply: Some(reply),
                ..
            } if cancel.load(Ordering::SeqCst) => {
                pending.fetch_sub(1, Ordering::SeqCst);
                shared.forget(&id);
                let _ = reply.send(Vec::new());
            }
            Job::Command { id, cancel, .. } | Job::Refresh { id, cancel, .. }
                if cancel.load(Ordering::SeqCst) =>
            {
                pending.fetch_sub(1, Ordering::SeqCst);
                shared.end_cancelled(&id, None);
            }
            Job::Command {
                id,
                call,
                progress,
                queued,
                cancel,
                reply,
            } => {
                {
                    let mut s = snapshot.lock().expect("snapshot");
                    s.running_tool = Some(call.tool.to_string());
                    s.activity = Some(("asking", Instant::now()));
                }
                let frame = match front.as_mut() {
                    Some(front) => run_command(
                        shared,
                        front,
                        &id,
                        &call,
                        progress.as_ref(),
                        Running {
                            queued,
                            cancel: &cancel,
                            snapshot,
                        },
                    ),
                    None => encode_or_log(&shared.transport.response(
                        &id,
                        &json!({
                            "kind": "failed", "revision": null,
                            "outcome": FailedOutcome::EngineError.as_str(),
                            "message": "the engine front end could not be created",
                            "universe": call.universe.as_str(),
                        }),
                        true,
                        None,
                    )),
                };
                if let Some(front) = front.as_mut() {
                    publish(front, snapshot, true);
                } else {
                    let mut s = snapshot.lock().expect("snapshot");
                    s.running_tool = None;
                    s.activity = None;
                }
                pending.fetch_sub(1, Ordering::SeqCst);
                if let Some(reply) = reply {
                    // A composite's part: answered to its coordinator, the
                    // worker idle (its child released) before it reads it.
                    shared.forget(&id);
                    let _ = reply.send(frame);
                } else if cancel.load(Ordering::SeqCst) {
                    // Cancelled while it ran: the child stopped it.
                    shared.end_cancelled(&id, Some(&frame));
                } else {
                    shared.finish(&id, &frame);
                }
            }
            Job::Refresh { id, call, cancel } => {
                // `session/refresh {wait}` (design §8.2): a failed front end
                // is reset first, then the child brings its revision up to
                // date with the disk (with `wait`, before answering).
                let builds_before = {
                    let mut s = snapshot.lock().expect("snapshot");
                    s.running_tool = Some("alsem_refresh".to_string());
                    s.activity = Some(("refresh", Instant::now()));
                    s.refresh.state = Some("running");
                    s.refresh.started_unix_ms = Some(now_unix_ms());
                    s.child
                        .as_ref()
                        .and_then(|c| c.session.as_ref())
                        .and_then(|s| s["builds"].as_u64())
                };
                let (outcome, is_error) = match front.as_mut() {
                    Some(front) => {
                        front.reset();
                        let r = front.refresh(call.wait);
                        // After a waited refresh the child is idle, so its
                        // counters (the new revision, the build's timing) are
                        // read for `alsem_status`; an unwaited one is still
                        // building, and its status would wait for the build.
                        publish(front, snapshot, call.wait);
                        if !call.wait && r.is_ok() {
                            // The child builds after answering: until the next
                            // call, nobody knows whether it still is.
                            snapshot.lock().expect("snapshot").activity =
                                Some(("refresh-started", Instant::now()));
                        }
                        match r {
                            Ok(v) if v.get("error").is_none() => (v, false),
                            Ok(v) => (v, true),
                            Err(e) => (json!({"error": e}), true),
                        }
                    }
                    None => {
                        let mut s = snapshot.lock().expect("snapshot");
                        s.running_tool = None;
                        s.activity = None;
                        drop(s);
                        (
                            json!({"error": "the engine front end could not be created"}),
                            true,
                        )
                    }
                };
                // What the refresh did (agent-tasks design §2.3): with
                // `wait`, the child says whether it built; without, it was
                // handed to the child, which runs it on its own.
                let did = if is_error {
                    None
                } else if !call.wait {
                    Some("queued")
                } else if outcome["built"] == json!(true) {
                    Some("rebuilt")
                } else {
                    Some("already-fresh")
                };
                let class = outcome["class"]
                    .as_str()
                    .map(class_name)
                    .map(str::to_string);
                let generation = outcome["revision"]["generation"].as_u64();
                {
                    let mut s = snapshot.lock().expect("snapshot");
                    let r = &mut s.refresh;
                    r.finished_unix_ms = Some(now_unix_ms());
                    if is_error {
                        r.state = Some("failed");
                        r.error = Some(
                            outcome["error"]
                                .as_str()
                                .map_or_else(|| outcome.to_string(), str::to_string),
                        );
                    } else if call.wait {
                        r.state = Some("completed");
                        r.did = did;
                        r.class.clone_from(&class);
                        r.generation = generation;
                        r.duration_ms = outcome["wallMs"].as_u64();
                    } else {
                        r.state = Some("queued");
                        r.finished_unix_ms = None;
                        r.builds_before = builds_before;
                    }
                }
                let mut body = json!({
                    "kind": "refresh",
                    "did": did,
                    "workspace": call.workspace,
                    "universe": call.universe.as_str(),
                    "waited": call.wait,
                    "engine": outcome,
                });
                if call.wait && !is_error {
                    body["class"] = json!(class);
                    body["files"] = outcome["changedFiles"].clone();
                    body["durationMs"] = outcome["wallMs"].clone();
                    body["generation"] = json!(generation);
                }
                pending.fetch_sub(1, Ordering::SeqCst);
                let msg = shared.transport.response(&id, &body, is_error, None);
                if cancel.load(Ordering::SeqCst) {
                    shared.end_cancelled(&id, Some(&encode_or_log(&msg)));
                } else {
                    shared.finish_value(&id, &msg);
                }
            }
        }
    }
    if let Some(mut front) = front {
        front.shutdown();
    }
}

/// How long an impact base child waits for a place in the children bound
/// (agent-tasks §10.6 step 3: 60 s; `AL_SEM_BASE_ADMIT_WAIT_MS` overrides,
/// for tests).
fn base_admit_wait() -> Duration {
    std::env::var("AL_SEM_BASE_ADMIT_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(Duration::from_secs(60), Duration::from_millis)
}

/// Run `program argv` as a one-shot child with `stdin`: its stdout as JSON
/// and its peak resident set (KiB, sampled), or why not (its stderr's tail).
/// A cancelled request kills it.
fn run_oneshot(
    program: &Path,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    argv: &[String],
    stdin: &str,
    cancel: &AtomicBool,
) -> Result<(Value, u64), String> {
    use std::io::{Read as _, Write as _};
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(argv)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("the base child could not start: {e}"))?;
    let pid = child.id();
    let mut si = child.stdin.take().ok_or("the base child has no stdin")?;
    let text = stdin.to_string();
    let writer = std::thread::spawn(move || {
        let _ = si.write_all(text.as_bytes());
    });
    let mut so = child.stdout.take().ok_or("the base child has no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let mut se = child.stderr.take().ok_or("the base child has no stderr")?;
    let err_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let mut peak = 0u64;
    let status = loop {
        if let Some((_, hwm)) = live_rss(pid) {
            peak = peak.max(hwm / 1024);
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(format!("the base child: {e}")),
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled during the base build".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = writer.join();
    let out = reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if !status.success() {
        let tail: String = String::from_utf8_lossy(&err)
            .lines()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        return Err(format!("the base child failed ({status}): {tail}"));
    }
    serde_json::from_slice(&out)
        .map(|v| (v, peak))
        .map_err(|e| format!("the base child's answer is no JSON: {e}"))
}

fn encode_or_log(msg: &Value) -> Vec<u8> {
    encode_frame(msg).unwrap_or_else(|e| {
        log(&format!("a response does not encode: {e}"));
        Vec::new()
    })
}

/// Publish the front end's state for a status; `ask_status` asks a running
/// child its `session/status` (cheap) after a command.
fn publish(front: &mut EngineFront, snapshot: &Mutex<Snapshot>, ask_status: bool) {
    let child = if ask_status && front.hello().is_some() && front.child_exited() == Some(false) {
        front.status().ok()
    } else {
        None
    };
    // A revision this worker holds no descriptor of (a new generation, or a
    // new child): its descriptor, asked once.
    let published = child
        .as_ref()
        .and_then(|c| c.revision.as_ref())
        .map(|r| format!("{}/{}", r.engine_instance_id, r.generation));
    let held = snapshot
        .lock()
        .expect("snapshot")
        .descriptor
        .as_ref()
        .map(|(k, _)| k.clone());
    let descriptor = match published {
        Some(k) if held.as_ref() != Some(&k) => front
            .descriptor()
            .ok()
            .filter(|d| !d.is_null())
            .map(|d| (k, Arc::new(d))),
        _ => None,
    };
    let stats = front.stats();
    let tail = front.stderr_tail();
    let keep = tail.len().saturating_sub(4096);
    let mut start = keep;
    while !tail.is_char_boundary(start) {
        start += 1;
    }
    let mut s = snapshot.lock().expect("snapshot");
    s.started = true;
    s.hello = front.hello().cloned();
    // An unwaited refresh the child ran on its own (its heavy queue is in
    // order, so the call just answered came after it): its outcome, from
    // the child's builds counter.
    if let (Some("queued"), false, Some(before), Some(session)) = (
        s.refresh.state,
        s.refresh.wait,
        s.refresh.builds_before,
        child.as_ref().and_then(|c| c.session.as_ref()),
    ) {
        let built = session["builds"].as_u64().is_some_and(|n| n > before);
        let r = &mut s.refresh;
        r.state = Some("completed");
        r.finished_unix_ms = Some(now_unix_ms());
        r.did = Some(if built { "rebuilt" } else { "already-fresh" });
        if built {
            r.class = session["lastBuildClass"]
                .as_str()
                .map(|c| class_name(c).to_string());
            r.duration_ms = session["lastBuildMs"].as_u64();
        }
        r.generation = child
            .as_ref()
            .and_then(|c| c.revision.as_ref())
            .map(|r| r.generation);
    }
    if child.is_some() || s.hello.is_none() {
        s.child_read_at = child.as_ref().map(|_| Instant::now());
        s.child = child;
    }
    if descriptor.is_some() {
        s.descriptor = descriptor;
    }
    s.activity = None;
    s.spawns = stats.spawns;
    s.deaths = stats.deaths;
    s.retired = stats.retired;
    s.completed = stats.completed;
    s.last_failure = front.last_failure();
    s.stderr_tail = tail[start..].to_string();
    s.backoff_ms = front.current_backoff().as_millis();
    s.running_tool = None;
}

/// Bytes of a file the engine spilled, checked against its length and
/// hash, the file then removed.
/// A part's answer from its response message: the envelope's head and its
/// stdout (inline, or read from its file), or why it has none (a failed
/// answer, a non-zero exit with its stderr).
/// The freshness of a composite answer (`alsem_tests`, `alsem_impact`),
/// gathered from its parts' headers (engine limits wave 0, B8): stale when
/// any part was served from an older revision (`latest-built`), with the
/// union of the parts' changed paths. Before, the composite header said
/// `stale: false` and `served: fresh` whatever its parts said.
#[derive(Default)]
struct PartsFreshness {
    stale: bool,
    changed: std::collections::BTreeSet<String>,
    truncated: bool,
    /// The parts' `engineStderr` (TLS-78), joined into the composite's.
    engine_stderr: Vec<Value>,
}

impl PartsFreshness {
    /// One part's `engineStderr`, failed parts included (read before
    /// [`part_answer`] judges the part).
    fn note_engine_stderr(&mut self, frame: &Value) {
        let head: Option<Value> = frame["result"]["content"][0]["text"]
            .as_str()
            .and_then(|t| serde_json::from_str(t).ok());
        if let Some(s) = head.as_ref().and_then(|h| h.get("engineStderr")) {
            self.engine_stderr.push(s.clone());
        }
    }

    /// One part's envelope header.
    fn note(&mut self, head: &Value) {
        if head["stale"] == json!(true) {
            self.stale = true;
        }
        if head["changedPathsTruncated"] == json!(true) {
            self.truncated = true;
        }
        for p in head["changedPaths"].as_array().into_iter().flatten() {
            if let Some(p) = p.as_str() {
                self.changed.insert(p.to_string());
            }
        }
    }

    /// The composite envelope's `freshness` block, and on a `cli` answer
    /// its `stale` and changed paths (cut as the wire cuts them).
    fn apply(self, envelope: &mut Value, requested: tools::Freshness) {
        envelope["freshness"] = super::freshness::answer_freshness(requested, self.stale);
        if let Some(s) = join_engine_stderr(&self.engine_stderr) {
            envelope["engineStderr"] = s;
        }
        if envelope["kind"] != "cli" {
            return;
        }
        let kept = crate::wire::CHANGED_PATHS_KEPT;
        let truncated = self.truncated || self.changed.len() > kept;
        let paths: Vec<String> = self.changed.into_iter().take(kept).collect();
        envelope["stale"] = json!(self.stale);
        envelope["changedPaths"] = json!(paths);
        envelope["changedPathsTruncated"] = json!(truncated);
    }
}

/// How much of the engine's own stderr an envelope carries as text.
const ENGINE_STDERR_TEXT: usize = 4096;

/// The longest wait for an ask's stderr mark after its answer.
/// (A starved drain thread on a loaded host, not a lost mark, is the
/// likely reason to wait long; a normal answer waits microseconds.)
const ENGINE_STDERR_MARK_WAIT: Duration = Duration::from_secs(1);

/// An envelope's `engineStderr` (TLS-78): `{bytes, text}` when the engine
/// printed during the call, `{unknown}` when that cannot be told, else none.
fn engine_stderr_json(s: &AskStderr) -> Option<Value> {
    match s {
        AskStderr::Counted { bytes: 0, .. } | AskStderr::NotSent => None,
        AskStderr::Counted { bytes, text } => Some(json!({"bytes": bytes, "text": text})),
        AskStderr::Unknown(why) => Some(json!({"unknown": why})),
    }
}

/// A composite's parts' `engineStderr`, joined: bytes summed, texts in
/// part order (the newest [`ENGINE_STDERR_TEXT`] bytes kept), any unknown
/// part's reason kept.
fn join_engine_stderr(parts: &[Value]) -> Option<Value> {
    if parts.is_empty() {
        return None;
    }
    let bytes: u64 = parts.iter().filter_map(|p| p["bytes"].as_u64()).sum();
    let text: String = parts.iter().filter_map(|p| p["text"].as_str()).collect();
    let cut = text.len().saturating_sub(ENGINE_STDERR_TEXT);
    let cut = (cut..=text.len())
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(text.len());
    let mut v = json!({});
    if bytes > 0 {
        v["bytes"] = json!(bytes);
        v["text"] = json!(&text[cut..]);
    }
    if let Some(why) = parts.iter().find_map(|p| p["unknown"].as_str()) {
        v["unknown"] = json!(why);
    }
    Some(v)
}

fn part_answer(frame: &Value) -> Result<(Value, String), String> {
    let content = frame["result"]["content"]
        .as_array()
        .ok_or_else(|| format!("a tests part answered no result: {frame}"))?;
    let head: Value = content
        .first()
        .and_then(|c| c["text"].as_str())
        .and_then(|t| serde_json::from_str(t).ok())
        .ok_or("a tests part's envelope does not decode")?;
    if head["kind"] == "failed" {
        return Err(head["message"].as_str().unwrap_or("failed").to_string());
    }
    let stdout = match content.get(1).and_then(|c| c["text"].as_str()) {
        Some(t) => t.to_string(),
        None => {
            let path = head["stdoutFile"]["path"]
                .as_str()
                .ok_or("a tests part has no stdout")?;
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let _ = std::fs::remove_file(path);
            text
        }
    };
    if head["exitCode"].as_u64() != Some(0) {
        let stderr: Vec<&str> = head["stderr"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        return Err(stderr.join("; "));
    }
    Ok((head, stdout))
}

fn take_spill(f: &SpillFile) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(&f.path).map_err(|e| format!("{}: {e}", f.path))?;
    if bytes.len() as u64 != f.bytes || crate::engine::ids::sha256_bytes_hex(&bytes) != f.sha256 {
        return Err(format!(
            "{}: length or hash differs from the answer",
            f.path
        ));
    }
    let _ = std::fs::remove_file(&f.path);
    Ok(bytes)
}

/// The value of `--<flag>=` in `argv`.
fn flag_value<'a>(argv: &'a [String], flag: &str) -> Option<&'a str> {
    let prefix = format!("--{flag}=");
    argv.iter()
        .take_while(|a| *a != "--")
        .find_map(|a| a.strip_prefix(&prefix))
}

/// Round 2 G12 (output validation r2 §3.6): an inline JSON answer over the
/// summary cap (8 KiB) carries the summary a file answer carries.
fn inline_needs_summary(text: &str) -> bool {
    text.len() > crate::engine::batch::output::SUMMARY_CAP_BYTES
}

/// A summary for an inline answer (round 2 G12): no index file, since the
/// full result is inline, so the index rows are dropped; the summary keeps
/// its own overflow accounting (`summaryTruncated`).
fn inline_summary(mut summary: Value) -> Value {
    if let Some(m) = summary.as_object_mut() {
        m.remove(crate::engine::result_index::ROWS_KEY);
        m.remove(crate::engine::result_index::SHARED_KEY);
    }
    bounded_summary(summary)
}

/// A renderer's summary as the envelope carries it. The renderer keeps its
/// summary under [`SUMMARY_CAP_BYTES`] itself (degrading to counts, MCP output
/// plan 1b); one over it anyway (a renderer bug) is replaced by its size,
/// never spilled and never left to grow the frame.
fn bounded_summary(summary: Value) -> Value {
    let bytes = summary.to_string().len();
    if bytes <= SUMMARY_CAP_BYTES {
        summary
    } else {
        json!({"omitted": "over the summary cap", "bytes": bytes})
    }
}

/// Output validation §5.2 (F42): move a summary's index rows into the
/// result index file beside the answer file `answer` (`<stem>.index.json`,
/// schema `al-sem.result-index/1`) and name it in the summary (`index:
/// {path, rows, sha256}`). A summary with no rows is left as it is; a file
/// that cannot be written leaves `index: {notWritten: <why>}`.
fn place_index(shared: &Shared, tool: &str, answer: &SpillFile, summary: &mut Value) {
    use crate::engine::result_index::{ROWS_KEY, SHARED_KEY, file_bytes};
    let shared_fields = summary.as_object_mut().and_then(|m| m.remove(SHARED_KEY));
    let Some(rows) = summary.as_object_mut().and_then(|m| m.remove(ROWS_KEY)) else {
        return;
    };
    let rows: Vec<Value> = rows.as_array().cloned().unwrap_or_default();
    let bytes = file_bytes(tool, &answer.path, &rows, shared_fields.as_ref());
    let answer_path = Path::new(&answer.path);
    let rel = answer_path
        .strip_prefix(shared.sink.instance())
        .unwrap_or(answer_path)
        .with_extension("index.json");
    let written = shared
        .sink
        .write_out(&rel.to_string_lossy(), &bytes)
        .map_err(|e| e.to_string());
    summary["index"] = match written {
        Ok(p) => json!({
            "path": p.to_string_lossy(),
            "rows": rows.len(),
            "sha256": crate::engine::ids::sha256_bytes_hex(&bytes),
        }),
        Err(why) => json!({"notWritten": why, "rows": rows.len()}),
    };
}

/// The characters an inline stdout takes in what the client reads: the
/// parsed JSON re-serialized as `output` when there is one, else the text
/// escaped as `stdoutText`; in UTF-16 units, as a JavaScript client counts.
pub(super) fn client_chars(text: &str, parsed: Option<&Value>) -> usize {
    let s = match parsed {
        Some(v) => v.to_string(),
        None => serde_json::to_string(text).unwrap_or_default(),
    };
    s.encode_utf16().count()
}

/// Whether an inline stdout would pass the client's character budget
/// (`budget`, when the call keeps it) once escaped, with
/// [`tools::MCP_ENVELOPE_ROOM_CHARS`] for the envelope: such an answer goes
/// to a file with its summary.
pub(super) fn over_client_budget(
    text: &str,
    parsed: Option<&Value>,
    budget: Option<usize>,
) -> bool {
    budget.is_some_and(|b| client_chars(text, parsed) + tools::MCP_ENVELOPE_ROOM_CHARS > b)
}

/// The extension of a file holding `argv`'s stdout.
fn extension(argv: &[String]) -> &'static str {
    match flag_value(argv, "format") {
        Some("json") => "json",
        _ => "txt",
    }
}

/// An infrastructure outcome answered instead of the CLI's.
type Refusal = (FailedOutcome, String);

/// r3 H5: a small lookup failure comes back inline. A tool whose stdout
/// always goes to a file (digest) answers inline when its outcome is
/// `ambiguous` or `not-found`, the engine returned the stdout inline, and
/// the complete stdout fits the call's inline cap; byte for byte the CLI
/// answer, in the requested format. An explicit `out` still writes a file.
fn lookup_failure_inline(
    call: &CommandCall,
    exit_code: u8,
    stdout: &Stdout,
    summary: Option<&Value>,
    stderr: &Stderr,
) -> bool {
    let Stdout::Text(text) = stdout else {
        return false;
    };
    if !call.always_file || call.out.is_some() {
        return false;
    }
    let stderr_lines = match stderr {
        Stderr::Lines(l) => l.lines(),
        Stderr::File(_) => Vec::new(),
    };
    let outcome = crate::engine::result_header::outcome_of_answer(
        exit_code,
        summary,
        Some(text),
        &stderr_lines,
    );
    matches!(outcome, "ambiguous" | "not-found")
        && text.len() <= crate::wire::clamp_inline(call.max_inline_bytes)
}

/// Move a stdout the call must deliver as a file (an `out`, a digest, or a
/// stdout the engine spilled) into the output folder; the bytes come back
/// when they were materialized. `Err`: the outcome to answer instead
/// (`refusedPath` or `engineError`).
fn place_stdout(
    shared: &Shared,
    call: &CommandCall,
    stdout: Stdout,
    lookup_failure_inline: bool,
) -> Result<(Stdout, Option<Vec<u8>>), Refusal> {
    let wants_file = call.out.is_some() || (call.always_file && !lookup_failure_inline);
    let was_file = matches!(stdout, Stdout::File(_));
    if !wants_file && !was_file {
        return Ok((stdout, None));
    }
    let bytes = match stdout {
        Stdout::Text(t) => t.into_bytes(),
        Stdout::File(f) => take_spill(&f).map_err(|e| (FailedOutcome::EngineError, e))?,
    };
    let refused = |e: SinkError| match e {
        SinkError::Refused(m) => (FailedOutcome::RefusedPath, m),
        SinkError::Io(m) => (
            FailedOutcome::RefusedPath,
            format!("writing the output: {m}"),
        ),
    };
    // Off Unix the sink writes nothing: a digest stays inline when it can.
    if !shared.sink.writable() && call.out.is_none() && !was_file {
        let text = String::from_utf8(bytes.clone()).expect("an inline stdout is UTF-8");
        return Ok((Stdout::Text(text), Some(bytes)));
    }
    let path = match &call.out {
        Some(out) => shared.sink.write_out(out, &bytes).map_err(refused)?,
        None => {
            let stem = call.tool.trim_start_matches("alsem_");
            shared
                .sink
                .write_new(stem, extension(&call.argv), &bytes)
                .map_err(refused)?
        }
    };
    let file = SpillFile::of(path.to_string_lossy().into_owned(), &bytes);
    Ok((Stdout::File(file), Some(bytes)))
}

/// A stderr or diagnostic file the engine spilled, moved into the output
/// folder.
fn place_spill(shared: &Shared, f: SpillFile, ext: &str) -> Result<SpillFile, String> {
    let bytes = take_spill(&f)?;
    let path = shared
        .sink
        .write_new("engine", ext, &bytes)
        .map_err(|e| e.to_string())?;
    Ok(SpillFile::of(path.to_string_lossy().into_owned(), &bytes))
}

/// One command call through the engine, answered as one bounded frame.
fn run_command(
    shared: &Shared,
    front: &mut EngineFront,
    id: &Value,
    call: &CommandCall,
    progress: Option<&Value>,
    job: Running<'_>,
) -> Vec<u8> {
    let Running {
        queued,
        cancel,
        snapshot,
    } = job;
    let queued_ms = queued.elapsed().as_millis();
    let notify = |p: u32, message: &str| {
        if let Some(token) = progress {
            shared.transport.progress(token, p, message);
        }
    };
    notify(0, &format!("{}: asking the engine", call.tool));
    let decisions = shared.decide.decide(&call.argv, call.diff_text.as_deref());
    let started = Instant::now();
    // A client cancellation becomes `session/cancel` for this ask; each phase
    // the child reports is what `alsem_status` says the engine is doing
    // (MCP output plan 3c).
    let mut on_phase = |p: &Value| {
        if let Some(phase) = p.get("phase").and_then(Value::as_str) {
            snapshot.lock().expect("snapshot").activity =
                Some((activity_name(phase), Instant::now()));
        }
    };
    let mut watch = crate::engine::host::front::Watch {
        cancel: Some(cancel),
        progress: Some(&mut on_phase),
    };
    let params = AskParams {
        argv: call.argv.clone(),
        diff_text: call.diff_text.clone(),
        decisions,
        max_inline_bytes: call.max_inline_bytes,
        freshness: match call.freshness {
            tools::Freshness::Fresh => crate::engine::resident::session::Freshness::Fresh,
            tools::Freshness::LatestBuilt => {
                crate::engine::resident::session::Freshness::LatestBuilt
            }
            tools::Freshness::Verify => crate::engine::resident::session::Freshness::Verify,
        },
        progress: true,
        ..AskParams::default()
    };
    // TLS-78: what the engine child prints itself during the call (a logger
    // line, an `eprintln!`) goes to its own stderr, not the answer's. Its
    // mark is in the pipe before the answer, so the wait is the drain
    // thread's read; the cap only bounds a child that wrote no mark.
    let answer = front.ask_with(params, &mut watch);
    let compute_ms = started.elapsed().as_millis();
    let engine_stderr = front.last_ask_stderr(ENGINE_STDERR_TEXT, ENGINE_STDERR_MARK_WAIT);
    let revision = answer.revision.clone();
    let meta = answer.meta.clone();
    let mut parsed = None;
    let mut cli_outcome: Option<&'static str> = None;
    let outcome = match answer.outcome {
        Outcome::Cli {
            exit_code,
            stdout,
            stderr,
            changed_paths,
            changed_paths_truncated,
            summary,
        } => {
            let inline = lookup_failure_inline(call, exit_code, &stdout, summary.as_ref(), &stderr);
            let placed = place_stdout(shared, call, stdout, inline).and_then(|(stdout, bytes)| {
                let stderr = match stderr {
                    Stderr::File(f) => Stderr::File(
                        place_spill(shared, f, "stderr")
                            .map_err(|e| (FailedOutcome::RefusedPath, e))?,
                    ),
                    lines => lines,
                };
                Ok((stdout, stderr, bytes))
            });
            match placed {
                Ok((stdout, stderr, _bytes)) => {
                    let json_format = flag_value(&call.argv, "format") == Some("json");
                    if let (Stdout::Text(t), true) = (&stdout, json_format) {
                        parsed = serde_json::from_str::<Value>(t).ok();
                    }
                    // Output validation §6.3 (F36): what the exit code means.
                    let stderr_lines = match &stderr {
                        Stderr::Lines(l) => l.lines(),
                        Stderr::File(_) => Vec::new(),
                    };
                    // Round-2 n08: the tool's structured outcome (its
                    // summary's, from its resolution diagnostics) first; the
                    // words only for an answer with none. A filed answer has
                    // no text here, and every exit 2 read `not-found` (an
                    // ambiguous digest selector included).
                    let text = match &stdout {
                        Stdout::Text(t) => Some(t.as_str()),
                        Stdout::File(_) => None,
                    };
                    cli_outcome = Some(crate::engine::result_header::outcome_of_answer(
                        exit_code,
                        summary.as_ref(),
                        text,
                        &stderr_lines,
                    ));
                    // Item T, T-W2-23: an inline answer the client would file
                    // anyway (its escaped form over the client's budget) goes
                    // to a file now, with its summary.
                    let stdout = match stdout {
                        Stdout::Text(t)
                            if over_client_budget(
                                &t,
                                parsed.as_ref(),
                                call.client_budget_chars,
                            ) && shared.sink.writable() =>
                        {
                            let stem = call.tool.trim_start_matches("alsem_");
                            match shared
                                .sink
                                .write_new(stem, extension(&call.argv), t.as_bytes())
                            {
                                Ok(path) => {
                                    parsed = None;
                                    Stdout::File(SpillFile::of(
                                        path.to_string_lossy().into_owned(),
                                        t.as_bytes(),
                                    ))
                                }
                                Err(e) => {
                                    log(&format!(
                                        "an answer over the client budget stays inline: {e}"
                                    ));
                                    Stdout::Text(t)
                                }
                            }
                        }
                        s => s,
                    };
                    // The renderer's summary (MCP output plan 1b): built from its
                    // own data before the frame is bounded, so `bound_frame`
                    // counts it; kept when the stdout is a file, the only case
                    // an agent needs it.
                    // §5.2 (F42): the index rows go to their file beside
                    // the answer, the summary names it.
                    let summary = match (&stdout, summary) {
                        (Stdout::File(f), Some(mut s)) => {
                            place_index(shared, call.tool, f, &mut s);
                            Some(bounded_summary(s))
                        }
                        // Round 2 G12: a large inline JSON answer gets the
                        // summary too (no index file: the result is inline).
                        (Stdout::Text(t), Some(s)) if json_format && inline_needs_summary(t) => {
                            Some(inline_summary(s))
                        }
                        // r3 §7 R2: a lookup failure a filed tool answers
                        // inline (H5) keeps the summary a filed answer would
                        // carry: its outcome and ready call (`next`).
                        (Stdout::Text(_), Some(s)) if inline => Some(inline_summary(s)),
                        _ => None,
                    };
                    Outcome::Cli {
                        exit_code,
                        stdout,
                        stderr,
                        changed_paths,
                        changed_paths_truncated,
                        summary,
                    }
                }
                Err((o, m)) => Outcome::failed(o, m),
            }
        }
        Outcome::Failed {
            outcome,
            message,
            diagnostic_file,
        } => Outcome::Failed {
            outcome,
            message,
            diagnostic_file: diagnostic_file
                .and_then(|f| place_spill(shared, f, "diagnostic").ok()),
        },
    };
    notify(1, &format!("{}: answered", call.tool));
    // The engine's timing, plus the front end's own queue time.
    let engine_timing = meta.timing.unwrap_or_default();
    let freshness = super::freshness::answer_freshness(call.freshness, meta.stale);
    let answer = Answer {
        id: id.clone(),
        outcome,
        revision,
        meta,
    };
    let mut extras = json!({
        "universe": call.universe.as_str(),
        "freshness": freshness,
        "timing": {
            "queuedMs": queued_ms as u64 + engine_timing.queued_ms,
            "waitedForBuildMs": engine_timing.waited_for_build_ms,
            "sharedFillMs": engine_timing.shared_fill_ms,
            "computeMs": compute_ms,
        },
    });
    // Only when the engine printed something during the call, or the count
    // is not known: an answer with none is unchanged (TLS-78).
    if let Some(v) = engine_stderr_json(&engine_stderr) {
        extras["engineStderr"] = v;
    }
    let wrap = |a: &Answer| {
        let mut envelope = serde_json::to_value(a).unwrap_or(Value::Null);
        let is_error = envelope["kind"] == "failed";
        if let Some(m) = envelope.as_object_mut() {
            m.remove("id");
            if !is_error {
                m.entry("stale").or_insert(json!(false));
                m.entry("changedPaths").or_insert(json!([]));
                m.entry("changedPathsTruncated").or_insert(json!(false));
                // Every line the answer prints or serializes is 1-based (MCP
                // output plan 1a).
                m.insert(
                    "lineBase".into(),
                    json!(crate::engine::line_base::LINE_BASE),
                );
                if let Some(o) = cli_outcome {
                    m.insert("outcome".into(), json!(o));
                }
            }
            if let Some(e) = extras.as_object() {
                for (k, v) in e {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        let output = if is_error { None } else { parsed.clone() };
        shared.transport.response(id, &envelope, is_error, output)
    };
    let spill = |kind: SpillKind, bytes: &[u8]| -> std::io::Result<SpillFile> {
        let ext = match kind {
            SpillKind::Stdout => "stdout",
            SpillKind::Stderr => "stderr",
            SpillKind::Diagnostic => "diagnostic",
        };
        let path = shared
            .sink
            .write_new("answer", ext, bytes)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(SpillFile::of(path.to_string_lossy().into_owned(), bytes))
    };
    bound_frame(answer, MAX_FRAME_BYTES, &wrap, &spill)
}
