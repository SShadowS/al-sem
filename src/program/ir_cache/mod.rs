//! ENG-110: a persistent cache of parsed dependency IR (spec
//! `docs/superpowers/specs/2026-11-18-eng110-ir-cache-design.md`).
//!
//! Engine processes of one binary stop re-parsing dependency files: the first writes each
//! package's lowered IR to `<root>/ir/<image key>/<text digest>.bin`, later ones read, hash and
//! decode it. The key is the running image (`key`), the name ENG-113's verified text digest.
//! Only the `main`s of `alsem`, `aldump` and `al-call-hierarchy` install it
//! ([`install_from_env`]); tests and in-process binaries never see it.

pub(crate) mod codec;
pub(crate) mod counters;
pub(crate) mod envelope;
pub(crate) mod key;
pub(crate) mod pe;
pub(crate) mod prune;
pub(crate) mod report;
pub(crate) mod seam;
pub mod stamp;

pub use report::{REPORT_TAG, ReportGuard, report_end};

use counters::Counters;
use key::IrKey;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(crate) use seam::parse_package;

/// The IR format, in every key and entry header. Bump it when the codec's bytes for an
/// unchanged IR change (the image key changes with any code change anyway).
/// 2: ENG-163's `ObjectDecl::declared_refs` and `request_page_tables`.
/// 3: ENG-163's `ObjectDecl::host_table_absent`, `namespace`, `extends_namespace` and
/// `FieldDecl::conditional`.
/// 4: ENG-163's speed fix: `ObjectDecl::declared_refs`, `request_page_tables` and
/// `host_table_absent` leave the IR (built on demand, `al_syntax::declared_refs`);
/// `FieldDecl::access`.
/// 5: ENG-256's `ObjectDecl::conditional` (the object is declared in an `#if` arm).
/// 6: ENG-593's `AlFile::recovery`.
/// 7: ENG-595's `ObjectDecl::request_page_tables` (back in the IR, read by the lowerer).
/// 8: ENG-652's `ObjectDecl::preproc_context`.
/// 9: ENG-741's `FieldDecl::table_relation`, `table_relation_in_some_builds` and
/// `option_members`, `FieldDecl::option_caption` as one `Option` per arm, and
/// `EnumValueDecl::ordinal` and `caption`.
/// 10: ENG-764's `ObjectDecl::keys_enabled`.
/// 11: ENG-312's `ObjectDecl::declared_calls`.
/// 12: ENG-828's `PageControl::hidden` and its `visibleoverride` kind.
/// 13: ENG-970's `Param::temporary` and `RoutineRare::return_temporary`.
/// 19: ENG-1237's `Recovery::cut_header` (14 to 18 belong to other changes).
/// 20: ENG-1226's `ObjectDecl::expression_divides`.
/// 21: ENG-1201's `ObjectDecl::extends_namespace_in_some_builds` and `other_names`, and ENG-1285's
/// `namespace_with_the_file`.
/// 22: ENG-1302's namespace in `ExprKind::DatabaseReference` and `PageControl::target_namespace`.
pub(crate) const IR_FORMAT: u32 = 22;

/// One process's IR cache: where it lives, whether it reads and writes, and its counters.
pub struct IrCache {
    /// `false` (`ALSEM_IR_CACHE=off`): counts and reports only; every file `skipped_off`.
    enabled: bool,
    /// The folder holding the key folders (`<root>/ir`, or `ALSEM_IR_CACHE_DIR`).
    ir_dir: PathBuf,
    /// ENG-113's text cache directory, whose entries a fill parses.
    text_dir: PathBuf,
    /// `ALSEM_IR_CACHE_VERIFY=1`: every hit is also parsed and compared.
    verify: bool,
    report: Option<PathBuf>,
    key: OnceLock<Result<IrKey, key::NoKey>>,
    pub(crate) counters: Counters,
    started: AtomicBool,
    /// The report's last line for this process is written (`end`, or `no key`).
    ended: AtomicBool,
    /// Set at the first `last-used` publish of this process.
    touched: AtomicBool,
    warned: [AtomicBool; 4],
    /// An `ALSEM_IR_CACHE` value that is neither `on` nor `off`, warned at the first use (the
    /// logger is not up yet when a `main` installs the cache).
    bad_switch: Option<String>,
}

/// Whether the cache is on when `ALSEM_IR_CACHE` is unset or empty: on, on every system.
/// TLS-117: Windows was off by default until the owner's acceptance of the Windows key passed
/// (2026-11-25, at `1e882726`); the owner accepted the narrower guarantee the same day
/// (q-20261125T135240-57cde933; the residual is stated in the design note's section 1).
/// `ALSEM_IR_CACHE=off` still turns it off.
pub(crate) const DEFAULT_ON: bool = true;

/// `ALSEM_IR_CACHE`: `on` or `off`, in any case; unset or empty is [`DEFAULT_ON`]. Anything else
/// is off, with the warning to give (sol/Fable r1: a typo never turns the cache on).
pub(crate) fn switch(v: Option<&std::ffi::OsStr>) -> (bool, Option<String>) {
    switch_with(v, DEFAULT_ON)
}

/// [`switch`] with the default given (tests check both defaults on any system).
pub(crate) fn switch_with(v: Option<&std::ffi::OsStr>, default_on: bool) -> (bool, Option<String>) {
    let Some(v) = v.filter(|v| !v.is_empty()) else {
        return (default_on, None);
    };
    match v.to_str().map(str::to_ascii_lowercase).as_deref() {
        Some("on") => (true, None),
        Some("off") => (false, None),
        _ => (
            false,
            Some(format!(
                "ALSEM_IR_CACHE={} is neither `on` nor `off`: the IR cache is off",
                v.to_string_lossy()
            )),
        ),
    }
}

/// Which one-time warning ([`IrCache::warn_once`]).
#[derive(Clone, Copy)]
pub(crate) enum Warn {
    RoundTrip = 0,
    Unwritable = 1,
    FolderFull = 2,
    NoKey = 3,
}

impl IrCache {
    pub(crate) fn new(
        enabled: bool,
        ir_dir: PathBuf,
        text_dir: PathBuf,
        verify: bool,
        report: Option<PathBuf>,
    ) -> Self {
        IrCache {
            enabled,
            ir_dir,
            text_dir,
            verify,
            report,
            key: OnceLock::new(),
            counters: Counters::default(),
            started: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            touched: AtomicBool::new(false),
            warned: Default::default(),
            bad_switch: None,
        }
    }

    /// A cache with its key given (tests: hashing the test binary per test is slow, and a
    /// test picks two keys at will).
    #[cfg(all(test, unix))]
    pub(crate) fn with_key(ir_dir: PathBuf, text_dir: PathBuf, verify: bool, key: IrKey) -> Self {
        let c = IrCache::new(true, ir_dir, text_dir, verify, None);
        let _ = c.key.set(Ok(key));
        c
    }

    /// The running image's key, hashed once, at the first use that needs it.
    pub(crate) fn key(&self) -> Option<IrKey> {
        self.key_result().as_ref().ok().copied()
    }

    /// Why there is no key (`None` when there is one).
    pub(crate) fn no_key(&self) -> Option<&key::NoKey> {
        self.key_result().as_ref().err()
    }

    /// Tests (Windows): whether the key has been attempted (made, or refused), without making
    /// it. An unstamped test binary is refused (`Unstamped`), which still counts.
    #[cfg(all(test, windows))]
    pub(crate) fn key_attempted(&self) -> bool {
        self.key.get().is_some()
    }

    fn key_result(&self) -> &Result<IrKey, key::NoKey> {
        // The warning is given at the first seam use (`first_use`): on Windows the key is made
        // in `main` before the logger is up.
        self.key.get_or_init(key::image_key)
    }

    pub(crate) fn warn_once(&self, w: Warn, msg: &str) {
        if !self.warned[w as usize].swap(true, Ordering::Relaxed) {
            log::warn!("{msg}");
        }
    }
}

static INSTALLED: OnceLock<IrCache> = OnceLock::new();
static SUSPENDED: AtomicUsize = AtomicUsize::new(0);

/// Install this process's cache from the environment: `ALSEM_IR_CACHE` (`on`, the default,
/// or `off`: count and report only), `ALSEM_IR_CACHE_DIR` (the `ir/` tree's folder),
/// `ALSEM_IR_CACHE_VERIFY=1`, `ALSEM_IR_CACHE_REPORT=<file>`. Called by the `main`s of
/// `alsem`, `aldump` and `al-call-hierarchy` only, never by `mint-goldens` or a test binary;
/// each holds the returned guard for its whole body, so every normal exit writes the report's
/// `end` line.
pub fn install_from_env() -> ReportGuard {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let (enabled, bad_switch) = switch(var("ALSEM_IR_CACHE").as_deref());
    // Paths only: nothing is made here (sol r1). A writer makes `ir/` at its first publish; a
    // cache-off or dependency-free run makes nothing, except `alsem batch`, whose check makes
    // the folders its caches would use before any job (TLS-116, `engine::batch::cache_guard`).
    // A standalone run's write guard makes nothing (TLS-120, `cache_guard::standalone`).
    let text_dir = crate::snapshot::cache::cache_dir_path();
    let ir_dir = ir_dir_from_env(&text_dir);
    let verify = var("ALSEM_IR_CACHE_VERIFY").is_some_and(|v| v == "1");
    let report = var("ALSEM_IR_CACHE_REPORT").map(PathBuf::from);
    let mut cache = IrCache::new(enabled, ir_dir, text_dir, verify, report);
    cache.bad_switch = bad_switch;
    let _ = INSTALLED.set(cache);
    // TLS-117: on Windows the key is computed EAGERLY, here (aldump's and al-call-hierarchy's
    // first statement; in alsem's `main` after the perf-trace setup), whenever the cache is on,
    // so the time between the image's load and its verification is milliseconds. No command is
    // skipped: an argv guess at which commands use the cache was wrong twice (sol final rounds
    // 1 and 2: `alsem batch -- --help`, `aldump --program-call-graph-stats --help`, where
    // `--help` is an operand), so the class is closed by not reading argv at all; a help call
    // pays the ~45 ms key. On Linux the key stays lazy (`/proc/self/exe` is the running inode
    // whenever it is read).
    #[cfg(windows)]
    if let Some(c) = INSTALLED.get().filter(|c| c.is_on()) {
        let _ = c.key();
    }
    ReportGuard::new()
}

/// The installed cache for the calling thread's seam use: `None` when none is installed, or
/// while a [`Suspend`] lives. A batch run uses it too (TLS-116): its write claims keep every
/// job write out of the cache folders ([`make_ir_dir`]).
pub(crate) fn installed() -> Option<&'static IrCache> {
    if SUSPENDED.load(Ordering::SeqCst) > 0 {
        return None;
    }
    INSTALLED.get()
}

/// Make `ir_dir` as a writer makes it: owner-only, its missing parents too. Best effort: a
/// failure leaves the folder missing or unusable, which a reader sees.
pub(crate) fn create_ir_dir(ir_dir: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(ir_dir);
    }
    // Windows (TLS-117): through the private walk: each component checked before anything is
    // made under it, so a refused parent gets no child (sol r1 P1-2).
    #[cfg(not(unix))]
    let _ = crate::snapshot::cache::create_cache_dir(ir_dir);
}

/// TLS-116: the installed IR cache's `ir/` folder, made now as its first writer would make it,
/// when this process would use it (installed, on, with a key); `None` otherwise. The caller
/// decides from what is there afterwards (`engine::batch::cache_guard`: a batch run's check,
/// which turns the cache off for the run when the folder is no directory).
pub fn make_ir_dir() -> Option<PathBuf> {
    let c = INSTALLED.get().filter(|c| c.is_on())?;
    c.key()?;
    create_ir_dir(&c.ir_dir);
    Some(c.ir_dir.clone())
}

/// The `ir/` tree's folder: `ALSEM_IR_CACHE_DIR`, else `<text_dir>/ir`.
fn ir_dir_from_env(text_dir: &std::path::Path) -> PathBuf {
    std::env::var_os("ALSEM_IR_CACHE_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| text_dir.join("ir"), PathBuf::from)
}

/// TLS-120: the IR cache's `ir/` folder for a process outside a batch run, made nowhere (the
/// folder is protected whether or not the cache is on): the installed cache's, else (a write
/// before [`install_from_env`]: the trace file) the environment's.
pub fn ir_root() -> PathBuf {
    INSTALLED.get().map_or_else(
        || ir_dir_from_env(&crate::snapshot::cache::cache_dir_path()),
        |c| c.ir_dir.clone(),
    )
}

/// Set when a batch run's snapshot turned the IR cache off for the run (TLS-116).
static BATCH_OFF: AtomicBool = AtomicBool::new(false);

/// TLS-116: turn the installed IR cache off for this process, as `ALSEM_IR_CACHE=off` does
/// (it still counts and reports): a batch run whose `ir/` folder is no directory after its
/// check made it, so the snapshot does not hold it.
pub fn disable() {
    BATCH_OFF.store(true, Ordering::SeqCst);
}

impl IrCache {
    /// Whether this cache reads and writes: on, and not turned off by a batch run.
    pub(crate) fn is_on(&self) -> bool {
        self.enabled && !BATCH_OFF.load(Ordering::SeqCst)
    }
}

/// TLS-116: the installed cache's report file (`ALSEM_IR_CACHE_REPORT`), which a batch run
/// registers as one of its writes.
pub fn report_path() -> Option<&'static std::path::Path> {
    INSTALLED.get()?.report.as_deref()
}

/// Turns the installed cache off while it lives (`aldump --session-refresh --verify`'s
/// cache-off reference build).
pub struct Suspend(());

impl Suspend {
    #[must_use]
    pub fn new() -> Self {
        SUSPENDED.fetch_add(1, Ordering::SeqCst);
        Suspend(())
    }
}

impl Default for Suspend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Suspend {
    fn drop(&mut self) {
        SUSPENDED.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Windows-native tests of `install_from_env` (the owner's Windows run; the Linux cross-check
/// only compiles them).
#[cfg(all(test, windows))]
mod windows_tests {
    /// The child half of [`the_windows_key_is_attempted_at_install`]: installs the cache and
    /// prints whether the key was attempted before any use.
    #[test]
    #[ignore = "run by the_windows_key_is_attempted_at_install as a child"]
    fn eager_key_child_mode() {
        if std::env::var_os("ALSEM_IR_EAGER_CHILD").is_none() {
            return;
        }
        let _report = super::install_from_env();
        let attempted = super::INSTALLED.get().is_some_and(|c| c.key_attempted());
        println!("EAGER={attempted}");
    }

    /// TLS-117 (sol final round 2): on Windows, `install_from_env` attempts the key at once
    /// whenever the cache is on, whatever the command (no argv input decides it); with the
    /// cache off it does not. The child is this test binary, unstamped, so the attempt is a
    /// refusal (`Unstamped`), which still shows it was made at install. In a child process
    /// because the installed cache is process-wide. Discrimination (owner's Windows run,
    /// pending): remove the eager `c.key()` from `install_from_env`: "on" prints EAGER=false
    /// and the test fails; restored, passes.
    #[test]
    fn the_windows_key_is_attempted_at_install() {
        let tmp = tempfile::tempdir().unwrap();
        let eager = |switch: &str| {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "program::ir_cache::windows_tests::eager_key_child_mode",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("ALSEM_IR_EAGER_CHILD", "1")
                .env("ALSEM_IR_CACHE", switch)
                .env_remove("ALSEM_IR_CACHE_REPORT")
                .env("ALSEM_IR_CACHE_DIR", tmp.path().join("ir"))
                .env("XDG_CACHE_HOME", tmp.path().join("xdg"))
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.success(), "{text}");
            // sol final 3: with --nocapture libtest prints `test ... ... EAGER=true` on one
            // line, so the value is found after `EAGER=` anywhere in a line; only the exact
            // words true or false count.
            let value = text
                .lines()
                .find_map(|l| {
                    l.split_once("EAGER=")
                        .map(|(_, v)| v.split_whitespace().next())
                })
                .flatten();
            match value {
                Some("true") => true,
                Some("false") => false,
                v => panic!("the child printed no EAGER=true|false (got {v:?}): {text}"),
            }
        };
        assert!(eager("on"), "cache on: the key is attempted at install");
        assert!(!eager("off"), "cache off: no key is attempted");
    }
}
