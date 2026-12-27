//! ⟨TLS-113, TLS-115⟩ The integration tests' one way to start a repo script
//! (`scripts/cdo-gate`, `cdo-speed`, `cdo-slot`, `ci-steps`, `land`, ...).
//!
//! Every subprocess of these tests that runs a script, or bash at all (a
//! stand-in, a preflight check, a git command whose merge driver is a script),
//! starts from it. A child starts from an empty environment: none of the caller's land, slot,
//! gate, speed or test-hook settings (a landing runs this suite through
//! `ci-steps all` inside its own CDO slot hold; an inherited `CDO_SLOT_OWNER`
//! renamed the slot's holder, TLS-113 review r1, sol), no `BASH_ENV`, no
//! `ALSEM_*`, no git variables a hook exported. Only what a shell, git and the
//! toolchain need, then git's test identity; each test adds its own settings.
//! `gate_scripts::scripts_see_none_of_the_callers_environment` pins it.
//!
//! Proof (TLS-113, 2026-11-21): `env_clear()` removed and the land tests run
//! with `CDO_SLOT_OWNER=leaked` exported ->
//! `land_holds_the_cdo_slot_from_start_to_end` FAILED (the holder read
//! `leaked`); restored -> passed.
#![allow(dead_code)]

use std::process::Command;

/// ⟨TLS-237⟩ The suspend log every script started through [`clean_env`]
/// reads: a path under `/dev/null`, so no file can ever exist there (a stub
/// that appends a fake suspend to it gets an error, never a shared log). The
/// scripts read it as "log not readable" and judge on the clock alone, as on a
/// CI runner with no `/coord`.
pub const NO_HOST_SLEEP_LOG: &str = "/dev/null/no-host-sleep-log.jsonl";

/// ⟨TLS-311⟩ The thermal zone folder cdo-speed reads under [`clean_env`]: none
/// can exist there, so it finds no zone and never waits for heat.
pub const NO_HOST_THERMAL_DIR: &str = "/dev/null/no-host-thermal";

/// ⟨TLS-322⟩ The cgroup folder cdo-gate reads under [`clean_env`]: no memory limit, and
/// a kill count that never moves.
pub const NO_HOST_CGROUP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/cgroup");

/// ⟨TLS-449⟩ The stand-in CDO goldens store cdo-gate checks under [`clean_env`]
/// (`CDO_GATE_TEST_GOLDENS`): one neutral blob, so a stub-cargo gate run passes the
/// store check without the private goldens.
pub const STAND_IN_CDO_GOLDENS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/common/cdo-goldens-stand-in"
);

/// Clear `cmd`'s environment down to the few variables every script needs.
///
/// Host dependencies kept on purpose (TLS-115 review r1, sol), each because a
/// script cannot run without it:
/// - `PATH`: where bash, python3, git, flock, taskset, perf and cargo are. A
///   test with stub tools puts its stub folder first and keeps the rest.
/// - `TMPDIR`: where `tempfile` and the scripts' `mktemp` put their files; the
///   test process made its own fixtures there already, so a child must agree.
/// - `HOME`: tools that read it (git with no global config, python) need some
///   value; a test with stub tools gives its own (TLS-115).
/// - `RUSTUP_HOME`, `CARGO_HOME`: where the toolchain lives (server1:
///   /opt/rustup, not under HOME); a script that runs cargo needs them.
///
/// The locale is pinned, never the caller's: `LANG=C.UTF-8` (land's
/// `[[:cntrl:]]` check and every script's text handling read it).
pub fn clean_env(cmd: &mut Command) -> &mut Command {
    cmd.env_clear();
    for k in ["PATH", "HOME", "TMPDIR", "RUSTUP_HOME", "CARGO_HOME"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    // ⟨TLS-160⟩ Never the tentacle's real slot (cdo-slot's default,
    // /work/.al-sem/cdo-slot): a test that forgets its own slot folder gets
    // this process's private throwaway one instead, with no memory floor (a
    // CI runner has ~7 GB; on CI such a test once found no slot at all). A
    // test's own CDO_SLOT_DIR or CDO_SLOT_MEM_MIN_GB, set after this, wins.
    cmd.env("CDO_SLOT_DIR", throwaway_slot())
        // ⟨TLS-308⟩ Never a real target folder (throwaway_target).
        .env("CARGO_TARGET_DIR", throwaway_target())
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        // ⟨TLS-289⟩ Nor the host's builds: a timed drain of a test counts only
        // the build names or scripts the test gives (none of the host's cargo,
        // nextest or ci-steps). The slot folder above holds every other piece
        // of slot state (holds, timings, entries, the timing gate).
        .env("CDO_SLOT_BUILD_NAMES", "tls89-none")
        .env("CDO_SLOT_BUILD_SCRIPTS", "tls89-none")
        // ⟨TLS-237⟩ Never the host's real suspend log (/coord/host/sleep.jsonl):
        // a real suspend there made a gate script's verdict VOID and failed a
        // task gate. A test that writes its own log sets its own path after this.
        .env("CDO_SLEEP_LOG", NO_HOST_SLEEP_LOG)
        // ⟨TLS-311⟩ Never the host's thermal zones: a hot host made cdo-speed
        // wait up to 600 s before each warm-up pass. No zone here, so no wait;
        // a test with a stand-in zone folder sets its own after this.
        .env("CDO_SPEED_THERMAL_DIR", NO_HOST_THERMAL_DIR)
        // ⟨TLS-322⟩ Never the host's own count of memory kills: another agent's kill
        // would fail a test's cdo-gate, and a GitHub runner has no count at all.
        .env("CDO_GATE_CGROUP", NO_HOST_CGROUP)
        .env("CDO_GATE_TEST_GOLDENS", STAND_IN_CDO_GOLDENS)
        // ⟨TLS-507⟩ Never kraken's real board; a test with a stand-in `kraken` switches it on.
        .env("KRAKEN_BOARD", "off")
        .env("LANG", "C.UTF-8")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t");
    // ⟨TLS-178⟩ cdo-slot's declared test hook: every keeper a child starts ends
    // once this test process is gone (killed outright too, when no Drop runs).
    // A test's acquire has no Claude PID and often no bind, and such keepers
    // lived for days. One fact, two variables, on purpose: cdo_slot's
    // `ALSEM_SLOT_TEST_OWNER` (the sentinel's mark) holds the same value, but
    // land must refuse this one (a declared hook) and accept that one, so
    // `land_script`'s `land_cmd` removes this one. Linux only (/proc), and no
    // made-up value elsewhere: a wrong start time ends every keeper at once.
    #[cfg(target_os = "linux")]
    cmd.env("CDO_SLOT_TEST_KEEPER_OWNER", test_process_mark());
    cmd
}

/// "<pid>.<start time>" of this test process (`/proc/<pid>/stat`, field 22),
/// as cdo-slot's `alive <pid> <start>` reads it.
#[cfg(target_os = "linux")]
pub fn test_process_mark() -> &'static str {
    static MARK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MARK.get_or_init(|| {
        let me = std::process::id();
        let stat =
            std::fs::read_to_string(format!("/proc/{me}/stat")).expect("read /proc/<me>/stat");
        let start = stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split(' ').nth(19))
            .expect("a start time in /proc/<me>/stat")
            .to_string();
        format!("{me}.{start}")
    })
}

/// This test process's throwaway slot folder (TLS-160, sol r1): made once per
/// process, atomically (`tempfile`: a fresh, unpredictable name), private
/// (mode 0700, set explicitly) and absolute, so no earlier entry or link can
/// stand in its place;
/// removed when the process exits (unix: `atexit`). Every test of one
/// `cargo test` process shares it (nextest runs each test in its own).
pub fn throwaway_slot() -> std::path::PathBuf {
    static SLOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| {
        let mut b = tempfile::Builder::new();
        b.prefix("alsem-test-slot.");
        // Private: tempfile's default here was 0755 (measured).
        #[cfg(unix)]
        b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let tmp = b.tempdir().expect("make the throwaway slot folder");
        // Absolute, or no slot at all (sol r2): never a relative fallback. Kept
        // only once that holds, so a failure still removes it (sol r3).
        let dir = std::fs::canonicalize(tmp.path()).expect("an absolute throwaway slot folder");
        let _ = tmp.keep();
        #[cfg(unix)]
        {
            extern "C" fn remove() {
                if let Some(d) = SLOT.get() {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
            // SAFETY: registers a plain `extern "C"` function with no state.
            unsafe { libc::atexit(remove) };
        }
        dir
    })
    .clone()
}

/// ⟨TLS-308⟩ This test process's throwaway cargo target folder, made like
/// [`throwaway_slot`] (fresh, private, absolute, removed at exit): every script a
/// test starts gets it as CARGO_TARGET_DIR, so a gate entry's build-folder check
/// (scripts/target_heal.py) never resolves, checks or resets a real target (a
/// helper run by hand reset a lane's `target/debug` 15 times, 2026-12-12). A test
/// whose fixture needs its own target sets CARGO_TARGET_DIR after [`clean_env`].
pub fn throwaway_target() -> std::path::PathBuf {
    static TARGET: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    TARGET
        .get_or_init(|| {
            let mut b = tempfile::Builder::new();
            b.prefix("alsem-test-target.");
            #[cfg(unix)]
            b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
            let tmp = b.tempdir().expect("make the throwaway target folder");
            let dir =
                std::fs::canonicalize(tmp.path()).expect("an absolute throwaway target folder");
            let _ = tmp.keep();
            #[cfg(unix)]
            {
                extern "C" fn remove() {
                    if let Some(d) = TARGET.get() {
                        let _ = std::fs::remove_dir_all(d);
                    }
                }
                // SAFETY: registers a plain `extern "C"` function with no state.
                unsafe { libc::atexit(remove) };
            }
            dir
        })
        .clone()
}

/// `Command::new(program)` with [`clean_env`] applied.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    clean_env(&mut cmd);
    cmd
}
