//! ⟨TLS-190⟩ The one suspend reader, `scripts/suspend_log.py`, through
//! `scripts/host-suspended --overlap / --window-start / --window-check`. Every
//! log is a literal file in kraken's format (`{"alive": ...}` heartbeats, suspend
//! lines with `suspended`, `resumed`, `seconds`, `kind`), written by the test:
//! the precondition stated by assignment, never asked of the tool. The clock is
//! the `CDO_HOST_SUSPENDED_FILE` hook (seconds, fractions kept).
//!
//! Planned discrimination proofs (one per guard; run with
//! `cargo test --test tooling suspend_log::`):
//! - `log_answer`'s `hits` always empty -> `a_suspend_inside_the_window_is_void` (red);
//! - the `resumed >= start - PAD_S` term dropped -> `suspends_outside_the_window_are_clear`
//!   "before" case (red); the `suspended <= end + PAD_S` term dropped -> its "after" case (red);
//! - `>=` made `>`, or PAD_S 0 -> `the_pad_edges` (red);
//! - `window_check`'s clock arm dropped -> `window_check_reads_both_sources` clock case
//!   (red); its log arm dropped -> the log case (red);
//! - an empty log taken as covering -> `overlap_is_unknown_where_the_log_does_not_cover`
//!   empty case (red); the end-side condition dropped -> its "no sign after" case (red);
//!   the gap check dropped -> its 331 s case (red);
//! - a bad line skipped (`continue`) -> `an_unreadable_log_is_unknown_never_clear` (red);
//!   (r1) the `suspended > resumed` check dropped, then `_utc`'s full-format match ->
//!   its trust cases (red);
//! - (r1) the gap exemption made `r >= b` alone -> `overlap_is_unknown_...`'s crash case (red);
//! - a null `suspended` read as no suspend -> `kraken_line_shapes` null case (red); an
//!   unknown `kind` read as no suspend -> its unknown-kind case (red); (TLS-337) `boot`
//!   not kept as a suspend, then `shutdown` not taken as a sign -> its boot cases (red); the
//!   `odd` check dropped, then an `odd` line's end not set, then moved by each later heartbeat,
//!   then its start taken from the last heartbeat -> its unknown-line cases (red); a fallen clock compared -> the fallen-clock case (red);
//! - `--clocks` made to open the log -> `plain_modes_never_open_the_log` hangs on the
//!   FIFO and its watchdog fails it (red);
//! - the clock compared in whole seconds -> `a_sub_second_clock_offset_is_no_suspend` (red);
//! - `CDO_SLEEP_LOG` taken out of host-suspended's `# test-hooks:` line ->
//!   `the_log_hook_is_a_declared_test_hook` (red).
#![cfg(unix)]

use std::path::Path;

const HS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");

/// Epoch seconds of `2026-12-01T<hms>Z`.
fn at(hms: &str) -> i64 {
    let (h, rest) = hms.split_once(':').unwrap();
    let (m, s) = rest.split_once(':').unwrap();
    // 2026-12-01T00:00:00Z
    1_796_083_200
        + h.parse::<i64>().unwrap() * 3600
        + m.parse::<i64>().unwrap() * 60
        + s.parse::<i64>().unwrap()
}

fn alive(hms: &str) -> String {
    format!("{{\"alive\":\"2026-12-01T{hms}Z\"}}\n")
}

fn suspend(from: Option<&str>, to: &str, kind: &str) -> String {
    let from = from.map_or("null".to_string(), |f| format!("\"2026-12-01T{f}Z\""));
    format!(
        "{{\"suspended\":{from},\"resumed\":\"2026-12-01T{to}Z\",\"seconds\":null,\"kind\":\"{kind}\"}}\n"
    )
}

/// `host-suspended <args>` with the log `log` (None: no such file) and the
/// clock file `clock` (None: unset, the real clocks); (exit, stdout).
fn hs(dir: &Path, log: Option<&str>, clock: Option<&str>, args: &[&str]) -> (Option<i32>, String) {
    let log_path = dir.join("sleep.jsonl");
    let _ = std::fs::remove_file(&log_path);
    if let Some(l) = log {
        std::fs::write(&log_path, l).unwrap();
    }
    let mut cmd = crate::clean_env::command("bash");
    cmd.arg(HS).args(args).env("CDO_SLEEP_LOG", &log_path);
    if let Some(c) = clock {
        let p = dir.join("clock");
        std::fs::write(&p, c).unwrap();
        cmd.env("CDO_HOST_SUSPENDED_FILE", p);
    }
    let out = cmd.output().expect("run scripts/host-suspended");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).trim().to_string(),
    )
}

fn overlap(log: &str, from: &str, to: &str) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (at(from).to_string(), at(to).to_string());
    hs(dir.path(), Some(log), None, &["--overlap", &a, &b])
}

/// A log covering 10:00..10:45 with heartbeats every 5 min and one suspend
/// 10:06..10:30 (no heartbeat while asleep).
fn day() -> String {
    [
        alive("10:00:00"),
        alive("10:05:00"),
        suspend(Some("10:06:00"), "10:30:00", "suspend"),
        alive("10:33:00"),
        alive("10:38:00"),
        alive("10:43:00"),
    ]
    .concat()
}

#[test]
fn a_suspend_inside_the_window_is_void() {
    let (code, out) = overlap(&day(), "10:10:00", "10:12:00");
    assert_eq!(code, Some(66), "{out}");
    assert_eq!(
        out,
        "VOID: host suspended 1440 s (log: 2026-12-01T10:06:00Z..2026-12-01T10:30:00Z suspend)"
    );
}

#[test]
fn suspends_outside_the_window_are_clear() {
    // Entirely after the suspend (resumed 10:30, start 10:31 - PAD).
    let (code, out) = overlap(&day(), "10:31:00", "10:40:00");
    assert_eq!((code, out.as_str()), (Some(0), ""));
    // Entirely before it (end 10:03 + PAD < suspended 10:06).
    let (code, out) = overlap(&day(), "10:01:00", "10:03:00");
    assert_eq!((code, out.as_str()), (Some(0), ""));
}

#[test]
fn the_pad_edges() {
    // resumed == start: VOID; resumed == start - 3 (beyond PAD 2): clear.
    assert_eq!(overlap(&day(), "10:30:00", "10:40:00").0, Some(66));
    assert_eq!(overlap(&day(), "10:30:02", "10:40:00").0, Some(66));
    assert_eq!(overlap(&day(), "10:30:03", "10:40:00").0, Some(0));
    // suspended == end + 2: VOID; end + 3: clear.
    assert_eq!(overlap(&day(), "10:01:00", "10:05:58").0, Some(66));
    assert_eq!(overlap(&day(), "10:01:00", "10:05:57").0, Some(0));
}

#[test]
fn overlap_is_unknown_where_the_log_does_not_cover() {
    let unknown = |log: &str, from: &str, to: &str| {
        let (code, out) = overlap(log, from, to);
        assert_eq!(code, Some(1), "{log} {from}..{to}: {out}");
        assert!(out.starts_with("unknown: "), "{out}");
    };
    unknown("", "10:01:00", "10:02:00");
    unknown(&day(), "09:00:00", "10:01:00"); // no sign at or before the start
    unknown(&day(), "10:44:00", "10:45:00"); // no sign at or after the end
    // Signs 330 s apart (the heartbeat's 300 s plus jitter): covered; 331 s: not.
    let gap = |s: &str| [alive("11:00:00"), alive(s)].concat();
    assert_eq!(overlap(&gap("11:05:30"), "11:01:00", "11:02:00").0, Some(0));
    unknown(&gap("11:05:31"), "11:01:00", "11:02:00");
    // The same 331 s gap with a suspend line covering it is a VOID, not a hole.
    let covered = [
        alive("11:00:00"),
        suspend(Some("11:00:10"), "11:05:31", "suspend"),
    ]
    .concat();
    assert_eq!(overlap(&covered, "11:01:00", "11:02:00").0, Some(66));
    // A jittered heartbeat (310 s) inside the limit: covered.
    let jitter = [alive("11:00:00"), alive("11:05:10"), alive("11:10:00")].concat();
    assert_eq!(overlap(&jitter, "11:06:00", "11:07:00").0, Some(0));
    // TLS-190 r1 (Fable): a suspend only excuses the part of a gap it covers.
    // The writer's last sign 11:00, then nothing until a suspend 11:30..12:00:
    // 11:00..11:30 is a hole (a crash, not a sleep), so a window in it is
    // unknown, never clear.
    let crash = [
        alive("11:00:00"),
        suspend(Some("11:30:00"), "12:00:00", "suspend"),
    ]
    .concat();
    unknown(&crash, "11:10:00", "11:12:00");
}

#[test]
fn an_unreadable_log_is_unknown_never_clear() {
    let bad = [
        alive("10:00:00"),
        "{not json\n".to_string(),
        alive("10:05:00"),
    ]
    .concat();
    let (code, out) = overlap(&bad, "10:01:00", "10:02:00");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.starts_with("unknown: unparsable: "), "{out}");
    let neither = [
        alive("10:00:00"),
        "{\"other\":1}\n".to_string(),
        alive("10:05:00"),
    ]
    .concat();
    assert_eq!(overlap(&neither, "10:01:00", "10:02:00").0, Some(1));
    // TLS-190 r1 (Fable): lines that cannot be trusted read as unparsable, not
    // as no suspend: `suspended` after `resumed` (a writer bug: a negative
    // interval, which would clear a window between the two), and a date with
    // no time, or no seconds (it would read as midnight).
    for bad in [
        suspend(Some("10:20:00"), "10:10:00", "suspend"),
        "{\"alive\":\"2026-12-01Z\"}\n".to_string(),
        "{\"alive\":\"2026-12-01T10:03Z\"}\n".to_string(),
    ] {
        // Heartbeats every 5 min: without the rule the window reads clear.
        let beats =
            |ts: &[&str]| -> String { ts.iter().map(|t| alive(&format!("{t}:00"))).collect() };
        let log = beats(&["10:00", "10:05", "10:10"]) + &bad + &beats(&["10:15", "10:20", "10:25"]);
        let (code, out) = overlap(&log, "10:12:00", "10:13:00");
        assert_eq!(code, Some(1), "{bad}: {out}");
        assert!(out.starts_with("unknown: unparsable: "), "{bad}: {out}");
        // ⟨TLS-337⟩ Only near it: one torn line must not stop every later timed run.
        assert_eq!(overlap(&log, "10:21:00", "10:22:00").0, Some(0), "{bad}");
    }
    // A missing log and no clock: unknown.
    let dir = tempfile::tempdir().unwrap();
    let (code, out) = hs(
        dir.path(),
        None,
        Some("x"),
        &["--window-check", "1796083200 -"],
    );
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with("unknown: clock not readable and missing: "),
        "{out}"
    );
}

#[test]
fn kraken_line_shapes() {
    // `suspended: null`: the suspend began after the last sign before `resumed`.
    let null = [
        alive("10:00:00"),
        suspend(None, "10:20:00", "hibernate"),
        alive("10:25:00"),
    ]
    .concat();
    let (code, out) = overlap(&null, "10:10:00", "10:11:00");
    assert_eq!(code, Some(66), "{out}");
    assert!(
        out.contains("2026-12-01T10:00:00Z..2026-12-01T10:20:00Z hibernate"),
        "{out}"
    );
    // ... and with no earlier sign: unknown.
    let alone = [suspend(None, "10:20:00", "suspend"), alive("10:25:00")].concat();
    assert_eq!(overlap(&alone, "10:10:00", "10:21:00").0, Some(1));
    // Every kind is a suspend, an unknown one too (named in the line); a
    // `seconds` of null and an extra key change nothing.
    for kind in ["hybrid-sleep", "suspend-then-hibernate", "x"] {
        let log = [
            alive("10:00:00"),
            suspend(Some("10:04:00"), "10:20:00", kind),
            alive("10:25:00"),
        ]
        .concat();
        let (code, out) = overlap(&log, "10:10:00", "10:11:00");
        assert_eq!(code, Some(66), "{kind}: {out}");
        assert!(out.ends_with(&format!(" {kind})")), "{out}");
    }
    let extra = "{\"alive\":\"2026-12-01T10:00:00Z\",\"host\":\"server1\"}\n".to_string()
        + &alive("10:05:00");
    assert_eq!(overlap(&extra, "10:01:00", "10:02:00").0, Some(0));
    // ⟨TLS-337⟩ `boot`: the host was down since the last sign before it, which is the
    // `shutdown` line after a clean stop. Windows wholly outside stay clear.
    let boot = "{\"boot\":\"2026-12-01T10:04:00Z\",\"boot_id\":\"b\"}\n".to_string();
    let stop = "{\"shutdown\":\"2026-12-01T10:02:00Z\",\"clean\":true,\"boot_id\":\"a\"}\n";
    let beats = alive("10:05:00") + &alive("10:10:00");
    let crashed = alive("10:00:00") + &boot + &beats;
    let clean = alive("10:00:00") + stop + &boot + &beats;
    for (log, from, to, want) in [
        (&crashed, "10:01:00", "10:01:30", Some(66)),
        (&clean, "10:01:00", "10:01:30", Some(0)),
        (&clean, "10:03:00", "10:03:30", Some(66)),
        (&clean, "10:01:00", "10:06:00", Some(66)),
        (&clean, "10:06:00", "10:07:00", Some(0)),
    ] {
        let (code, out) = overlap(log, from, to);
        assert_eq!(code, want, "{log} {from}..{to}: {out}");
        assert!(code == Some(0) || out.ends_with(" boot)"), "{out}");
    }
    // A line of an unknown kind: unknown from the last but one heartbeat before it to the
    // first after it, and on to the end of the log while none has come; elsewhere the log
    // still answers.
    let new = "{\"new\":\"2026-12-01T10:07:00Z\"}\n";
    let odd = [
        &alive("09:55:00"),
        &alive("10:00:00"),
        &alive("10:05:00"),
        new,
        &alive("10:10:00"),
        &alive("10:15:00"),
    ]
    .concat();
    assert_eq!(overlap(&odd, "09:56:00", "09:57:00").0, Some(0));
    assert_eq!(overlap(&odd, "10:12:00", "10:13:00").0, Some(0));
    for (log, from, to) in [
        (odd.clone(), "10:01:00", "10:02:00"),
        (odd.clone(), "10:06:00", "10:06:30"),
        (
            [
                &alive("10:00:00"),
                new,
                &suspend(Some("10:20:00"), "10:21:00", "x"),
            ]
            .concat(),
            "10:03:00",
            "10:04:00",
        ),
        // The first heartbeat after it closes it, not a later line with an earlier time.
        (odd.clone() + &alive("10:06:00"), "10:08:00", "10:09:00"),
    ] {
        let (code, out) = overlap(&log, from, to);
        assert_eq!(code, Some(1), "{log}: {out}");
        assert!(out.ends_with(": an unknown kind"), "{out}");
    }
}

#[test]
fn window_check_reads_both_sources() {
    let dir = tempfile::tempdir().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // A token taken at clock reading 100 s, 60 s ago.
    let token = format!("{} {}", now - 60, 100_000_000_000u64);
    // Empty log, flat clock: clear. Clock +5: VOID, source clock.
    assert_eq!(
        hs(
            dir.path(),
            Some(""),
            Some("100"),
            &["--window-check", &token]
        )
        .0,
        Some(0)
    );
    let (code, out) = hs(
        dir.path(),
        Some(""),
        Some("105"),
        &["--window-check", &token],
    );
    assert_eq!(code, Some(66), "{out}");
    assert_eq!(out, "VOID: host suspended 5 s (clock: +5 s)");
    // A suspend line 30 s ago, flat clock (a time namespace, or a reboot): VOID, source log.
    let iso = |t: u64| {
        let out = std::process::Command::new("date")
            .args(["-u", "-d", &format!("@{t}"), "+%Y-%m-%dT%H:%M:%SZ"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let line = format!(
        "{{\"suspended\":\"{}\",\"resumed\":\"{}\",\"seconds\":10,\"kind\":\"suspend\"}}\n",
        iso(now - 40),
        iso(now - 30)
    );
    let (code, out) = hs(
        dir.path(),
        Some(&line),
        Some("100"),
        &["--window-check", &token],
    );
    assert_eq!(code, Some(66), "{out}");
    assert!(out.starts_with("VOID: host suspended 10 s (log: "), "{out}");
    // No log file (GitHub CI, Windows): the clock decides.
    assert_eq!(
        hs(dir.path(), None, Some("100"), &["--window-check", &token]).0,
        Some(0)
    );
    assert_eq!(
        hs(dir.path(), None, Some("103"), &["--window-check", &token]).0,
        Some(66)
    );
    // An unparsable line with a flat clock: unknown (it may be the suspend).
    let (code, out) = hs(
        dir.path(),
        Some("garbage\n"),
        Some("100"),
        &["--window-check", &token],
    );
    assert_eq!(code, Some(1), "{out}");
    // ⟨TLS-337⟩ A line of an unknown kind near the window too.
    let odd = format!("{{\"alive\":\"{}\"}}\n{{\"new\":1}}\n", iso(now - 30));
    let (code, out) = hs(
        dir.path(),
        Some(&odd),
        Some("100"),
        &["--window-check", &token],
    );
    assert_eq!(code, Some(1), "{out}");
    // A clock that fell (the host booted since the token) says nothing, so the log decides.
    let args = ["--window-check", token.as_str()];
    assert_eq!(hs(dir.path(), Some(""), Some("0"), &args).0, Some(1));
}

#[test]
fn a_sub_second_clock_offset_is_no_suspend() {
    // Readings a few microseconds either side of a whole second: whole-second
    // printouts (100 and 101) would call it a 1 s suspend.
    let dir = tempfile::tempdir().unwrap();
    let token = format!("1796083200 {}", 100_999_996_000u64);
    let (code, out) = hs(
        dir.path(),
        None,
        Some("101.000001"),
        &["--window-check", &token],
    );
    assert_eq!((code, out.as_str()), (Some(0), ""));
}

#[test]
fn window_start_prints_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out) = hs(dir.path(), None, Some("100.5"), &["--window-start"]);
    assert_eq!(code, Some(0), "{out}");
    let (t, ns) = out.split_once(' ').expect("two fields");
    assert!(t.parse::<f64>().is_ok(), "{out}");
    assert_eq!(ns, "100500000000");
    let (_, out) = hs(dir.path(), None, Some("bad"), &["--window-start"]);
    assert!(out.ends_with(" -"), "an unreadable clock is `-`: {out}");
}

/// The plain and `--clocks` modes sit on every awake deadline: a log that never
/// delivers (a FIFO no one writes) must not stall them, and their output keeps
/// today's shape.
#[test]
fn plain_modes_never_open_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    for (args, shape) in [
        (&[][..], r"^[0-9]+$"),
        (&["--clocks"][..], r"^[0-9]+ [0-9]+ [0-9]+$"),
    ] {
        let out = crate::clean_env::command("timeout")
            .args(["30", "bash", HS])
            .args(args)
            .env("CDO_SLEEP_LOG", &fifo)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{args:?} stalled or failed: {out:?}"
        );
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert!(
            regex::Regex::new(shape).unwrap().is_match(&text),
            "{args:?}: {text}"
        );
    }
}

/// `CDO_SLEEP_LOG` is a declared test hook (TLS-113): a real landing refuses to
/// start with it set (`land_refuses_...` covers the refusal for every name the
/// declaration lists), so a fake log can never decide a real gate.
///
/// Proof (2026-12-04, with Edit): `gate-env --test-hooks` printing nothing ->
/// red here, and `land_refuses_and_leaves_nothing_behind` red (land: "cannot
/// read the gate scripts' declared test hooks"); restored -> both passed.
#[test]
fn the_log_hook_is_a_declared_test_hook() {
    let src = std::fs::read_to_string(HS).unwrap();
    assert!(
        src.lines().any(|l| l.starts_with("# test-hooks:")
            && l.split_whitespace().any(|w| w == "CDO_SLEEP_LOG")),
        "host-suspended declares no CDO_SLEEP_LOG test hook"
    );
    let out = crate::clean_env::command("python3")
        .args([
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/gate-env"),
            "--test-hooks",
        ])
        .output()
        .unwrap();
    let hooks = String::from_utf8_lossy(&out.stdout);
    assert!(
        hooks.split_whitespace().any(|w| w == "CDO_SLEEP_LOG"),
        "{hooks}"
    );
}

/// A TRIPWIRE, not a use test: every timed script names the shared reader (the
/// same shape as `every_timing_test_holds_the_timing_lock`). It shows the call
/// exists, not that it decides anything; the gate_scripts, land_script and
/// before_after tests carry that.
#[test]
fn every_timed_script_names_the_reader() {
    for (f, needle) in [
        ("cdo-speed", "suspend_log.window_check"),
        ("cdo-before-after", "suspend_log.window_check"),
        ("ci-steps", "--window-check"),
        ("cdo-gate", "--window-check"),
    ] {
        let src =
            std::fs::read_to_string(format!("{}/scripts/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert!(src.contains(needle), "scripts/{f} does not call {needle}");
    }
}
