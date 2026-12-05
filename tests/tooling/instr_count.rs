//! `scripts/instr-count` (TLS-187): one exact user-mode instruction count, or a
//! refusal. A stub perf (`INSTR_COUNT_PERF`) writes a given `perf stat -v -x,`
//! output to the `-o` file, records its argv and its CPU affinity, and runs the
//! command; `INSTR_COUNT_CORE_CPUS` points at the P-core list (absent: a CPU
//! that is not hybrid). No test here runs the real perf.
//!
//! Discrimination proofs: each break made with Edit, the narrowest run
//! (`cargo nextest run -p al-sem --test tooling instr_count`), reverted, green again;
//! logs in /work/.al-sem/tools-notes/tls187/proofs/.

use std::path::Path;

const PERF_STUB: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$STUB_DIR/argv"
grep '^Cpus_allowed_list' /proc/self/status > "$STUB_DIR/affinity"
out=
while [ $# -gt 0 ]; do
    case $1 in -o) out=$2; shift ;; --) shift; break ;; esac
    shift
done
cp "$STUB_DIR/perf.out" "$out"
exec "$@"
"#;

/// perf's `-v` line and `-x,` row for one event: `count` is a number or
/// perf's `<not counted>`/`<not supported>`; `ena`/`run` in ns.
fn event(name: &str, count: &str, ena: u64, run: u64) -> String {
    // perf: a whole percent; 100.00 for an event never enabled.
    let pct = (100 * run).checked_div(ena).unwrap_or(100) as f64;
    let v_count = if count.starts_with('<') { "0" } else { count };
    format!("{name}: {v_count} {ena} {run}\n{count},,{name},{run},{pct:.2},,\n")
}

const CORE: &str = "cpu_core/instructions/u";
const ATOM: &str = "cpu_atom/instructions/u";

/// cpu_atom never ran: `<not counted>` enabled for the run, 0 ns running
/// (0.00 %), the healthy reading (`instr_count_reads_the_atom_event_as_cdo_speed_does`).
fn atom_idle() -> String {
    event(ATOM, "<not counted>", 5_000_000, 0)
}

/// A whole cpu_core count of 1000 (running = enabled), cpu_atom never ran.
fn core_only() -> String {
    format!(
        "# started on Tue Dec  1 00:52:21 2026\n\n{}{}",
        event(CORE, "1000", 5_000_000, 5_000_000),
        atom_idle()
    )
}

/// The first CPU this test process may run on (from `Cpus_allowed_list`), so
/// the pin is valid in any cpuset.
fn first_cpu() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let list = status
        .lines()
        .find_map(|l| l.strip_prefix("Cpus_allowed_list:"))
        .expect("Cpus_allowed_list in /proc/self/status")
        .trim();
    list.split([',', '-']).next().unwrap().to_string()
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    argv: String,
    affinity: String,
}

/// Runs `scripts/instr-count -- <cmd>` with the stub perf printing `perf_out`.
/// `cpus`: the P-core list file's text, or None for a CPU that is not hybrid.
fn run(dir: &Path, cpus: Option<&str>, perf_out: &str, cmd: &[&str]) -> Run {
    use std::os::unix::fs::PermissionsExt;
    let perf = dir.join("perf");
    std::fs::write(&perf, PERF_STUB).unwrap();
    std::fs::set_permissions(&perf, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("perf.out"), perf_out).unwrap();
    let _ = std::fs::remove_file(dir.join("argv"));
    let _ = std::fs::remove_file(dir.join("affinity"));
    let cpus_file = dir.join("cpu_core_cpus");
    match cpus {
        Some(text) => std::fs::write(&cpus_file, text).unwrap(),
        None => {
            let _ = std::fs::remove_file(&cpus_file);
        }
    }
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/instr-count"))
        .arg("--")
        .args(cmd)
        .env("INSTR_COUNT_PERF", &perf)
        .env("INSTR_COUNT_CORE_CPUS", &cpus_file)
        .env("STUB_DIR", dir)
        .output()
        .expect("spawn bash scripts/instr-count");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        argv: read("argv"),
        affinity: read("affinity"),
    }
}

/// Refused: exit 3, no number, and the reason contains `why`.
#[track_caller]
fn assert_refused(got: &Run, why: &str) {
    assert_eq!(got.code, Some(3), "{why}: {}", got.stderr);
    assert!(got.stdout.is_empty(), "{why}: printed {:?}", got.stdout);
    assert!(got.stderr.contains(why), "{why}: {}", got.stderr);
}

/// A whole P-core count prints one integer on stdout and its method on stderr;
/// the command's own stdout goes to stderr; perf runs pinned to the listed
/// P-cores, unscaled, with -v, both PMUs in pinned groups.
///
/// Proof (2026-12-03, p01): `pin=()` in the hybrid branch -> the affinity is
/// the test's whole list (`0-21`), not its first CPU (red); restored, green.
#[test]
fn instr_count_counts_pinned_and_says_how() {
    let dir = tempfile::tempdir().unwrap();
    let cpu = first_cpu();
    let got = run(
        dir.path(),
        Some(&format!("{cpu}\n")),
        &core_only(),
        &["echo", "hello"],
    );
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(got.stdout, "1000\n");
    let method = format!("instr-count: pinned to {cpu}, cpu_core+cpu_atom, unscaled");
    assert!(got.stderr.contains(&method), "{}", got.stderr);
    assert!(got.stderr.contains("hello"), "{}", got.stderr);
    assert_eq!(got.affinity.trim(), format!("Cpus_allowed_list:\t{cpu}"));
    let argv: Vec<&str> = got.argv.lines().collect();
    for want in [
        "stat",
        "-v",
        "--no-scale",
        "-x,",
        "{cpu_core/instructions/u}:D",
        "{cpu_atom/instructions/u}:D",
    ] {
        assert!(argv.contains(&want), "{want} not in {argv:?}");
    }
}

/// A count on cpu_atom is work that left the pin: refused, and named so even
/// when cpu_core's running time also fell short of its enabled time (a command
/// that ran half on an E-core: an event is enabled while its task runs on
/// either core type), which would otherwise read as a rival perf user.
///
/// Proofs (2026-12-03): the E-core refusal (`((count == 0)) || refuse ...`)
/// removed -> the first case exits 0 with a number (red on the count; p02);
/// restored, green. The cpu_atom pass moved after the cpu_core loop -> the
/// second case is refused as "2500000 ns less than it was enabled", not as
/// E-core work (red; p03); restored, green.
#[test]
fn instr_count_refuses_e_core_work_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let cpus = format!("{}\n", first_cpu());
    let whole_core = format!(
        "{}{}",
        event(CORE, "1000", 5_000_000, 5_000_000),
        event(ATOM, "1000", 5_000_000, 5_000_000)
    );
    let got = run(dir.path(), Some(&cpus), &whole_core, &["true"]);
    assert_refused(&got, "work ran on an E-core");

    let half_each = format!(
        "{}{}",
        event(CORE, "1000", 5_000_000, 2_500_000),
        event(ATOM, "1000", 5_000_000, 2_500_000)
    );
    let got = run(dir.path(), Some(&cpus), &half_each, &["true"]);
    assert_refused(&got, "work ran on an E-core");
}

/// A cpu_core counter that ran less than it was enabled (a rival pinned perf
/// user took it for part of the run) is refused, judged on perf -v's exact
/// nanoseconds. A whole count whose CSV percent perf cut to 99 still counts
/// (the TLS-143 shape), so the CSV percent is never the check.
///
/// Proof (2026-12-03, p04): the `enabled - running > skew_ns` refusal off ->
/// the rival case exits 0 (red); restored, green.
#[test]
fn instr_count_refuses_a_counter_that_ran_less_than_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let cpus = format!("{}\n", first_cpu());
    let rival = format!(
        "{}{}",
        event(CORE, "1000", 5_000_000, 4_500_000),
        atom_idle()
    );
    let got = run(dir.path(), Some(&cpus), &rival, &["true"]);
    assert_refused(&got, "ns less than it was enabled");

    // Within the allowance, the CSV cut to 99: whole.
    let cut = format!(
        "{}{}",
        event(CORE, "1000", 5_000_000, 4_999_000),
        atom_idle()
    );
    assert!(cut.contains(",99.00,"), "{cut}");
    let got = run(dir.path(), Some(&cpus), &cut, &["true"]);
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(got.stdout, "1000\n");
}

/// cpu_atom is read as cdo-speed reads a PMU (scripts/cdo-speed:1217-1220,
/// measured on server1): `<not counted>` enabled for the run with running 0
/// (0.00 %) is a PMU the command never ran on, healthy, and the count is taken;
/// enabled 0 (`<not counted>` at 100.00 %) or no -v line is a pinned group that
/// never got its counter, so E-core work cannot be ruled out: refused. TLS-196's
/// real run confirms how perf 7.0 prints it for a pinned command.
///
/// Proofs (2026-12-03): the atom pass's enabled-time refusal removed -> the
/// first never-got-its-counter case exits 0 (red; p15); restored, green. That
/// refusal made to refuse enabled > 0 too -> the healthy case exits 3 (red, and
/// every test using the healthy reading with it; p16); restored, green.
#[test]
fn instr_count_reads_the_atom_event_as_cdo_speed_does() {
    let dir = tempfile::tempdir().unwrap();
    let cpus = format!("{}\n", first_cpu());
    let core = event(CORE, "1000", 5_000_000, 5_000_000);
    let got = run(
        dir.path(),
        Some(&cpus),
        &format!("{core}{}", atom_idle()),
        &["true"],
    );
    assert!(atom_idle().contains(",0.00,"), "the healthy case is 0.00 %");
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(got.stdout, "1000\n");

    for atom in [
        event(ATOM, "<not counted>", 0, 0),
        format!("<not counted>,,{ATOM},0,100.00,,\n"),
    ] {
        assert!(atom.contains(",100.00,"), "{atom}");
        let got = run(dir.path(), Some(&cpus), &format!("{core}{atom}"), &["true"]);
        assert_refused(&got, "the cpu_atom group never got its counter");
    }
}

/// Each refusal of what is not a count, one case per guard, never read as 0.
///
/// Proofs (2026-12-03), each guard broken alone, red, restored, green:
/// - `<not supported>`: the cpu_core number check made `|| continue` -> exit 0
///   (red; p06).
/// - an event missing (perf printed nothing and exited 1, as when it cannot
///   open its events): the missing-event loop removed -> exit 4, "the command
///   exited 1", taken for the command's failure (red on the exit code; p07).
/// - the -v line disagreeing with its row: that check removed -> exit 0
///   (red; p08).
/// - a row printed twice: `seen <= 2` removed -> exit 0 (red; p09).
/// - no -v line for cpu_core: the enabled-time check removed -> still exit 3,
///   refused by the -v disagreement check ("-" against the row), so red on the
///   message only (p10). The two guards overlap: a missing -v line is the only
///   way to have no enabled time.
/// - cpu_core `<not counted>`: that refusal removed -> still exit 3, refused
///   by the number check ("reads nc"), red on the message only (p11).
#[test]
fn instr_count_refuses_what_is_not_a_count() {
    let dir = tempfile::tempdir().unwrap();
    let cpus = format!("{}\n", first_cpu());
    let whole = event(CORE, "1000", 5_000_000, 5_000_000);
    let cases: [(String, &[&str], &str); 6] = [
        (
            format!("<not counted>,,{CORE},0,0.00,,\n{}", atom_idle()),
            &["true"],
            "cpu_core/instructions/u was <not counted>",
        ),
        (
            format!("<not supported>,,{CORE},0,0.00,,\n{}", atom_idle()),
            &["true"],
            "reads <not supported>",
        ),
        (String::new(), &["false"], "missing from perf's output"),
        (
            format!("1000,,{CORE},5000000,100.00,,\n{}", atom_idle()),
            &["true"],
            "no enabled time",
        ),
        (
            format!(
                "{CORE}: 999 5000000 5000000\n1000,,{CORE},5000000,100.00,,\n{}",
                atom_idle()
            ),
            &["true"],
            "disagrees with its row",
        ),
        (
            format!("{whole}1000,,{CORE},5000000,100.00,,\n{}", atom_idle()),
            &["true"],
            "more than once",
        ),
    ];
    for (perf_out, cmd, why) in cases {
        let got = run(dir.path(), Some(&cpus), &perf_out, cmd);
        assert_refused(&got, why);
    }
}

/// A P-core list that is not a CPU list is a usage error (exit 2), never a
/// pin taskset would reject: then perf never runs and the reason is lost.
///
/// Proof (2026-12-03, p12): the CPU-list check removed -> taskset rejects the
/// list, exit 3, "missing from perf's output (perf exit 1)" (red on the exit
/// code); restored, green.
#[test]
fn instr_count_refuses_a_p_core_list_that_is_not_one() {
    let dir = tempfile::tempdir().unwrap();
    let got = run(dir.path(), Some("0-3 garbage\n"), &core_only(), &["true"]);
    assert_eq!(got.code, Some(2), "{}", got.stderr);
    assert!(got.stdout.is_empty(), "{}", got.stdout);
    assert!(got.stderr.contains("not a CPU list"), "{}", got.stderr);
}

/// A command that fails gives no number (exit 4, its code named).
///
/// Proof (2026-12-03, p13): the `rc != 0` check off -> exit 0 with a number
/// (red); restored, green.
#[test]
fn instr_count_gives_no_number_for_a_failed_command() {
    let dir = tempfile::tempdir().unwrap();
    let cpus = format!("{}\n", first_cpu());
    let got = run(dir.path(), Some(&cpus), &core_only(), &["false"]);
    assert_eq!(got.code, Some(4), "{}", got.stderr);
    assert!(got.stdout.is_empty(), "{}", got.stdout);
    assert!(
        got.stderr.contains("the command exited 1"),
        "{}",
        got.stderr
    );
}

/// A CPU that is not hybrid (no P-core list): one plain event, unpinned, the
/// same refusals, and the method says "one PMU".
#[test]
fn instr_count_counts_one_pmu_where_the_cpu_is_not_hybrid() {
    let dir = tempfile::tempdir().unwrap();
    let plain = event("instructions:u", "777", 5_000_000, 5_000_000);
    let got = run(dir.path(), None, &plain, &["true"]);
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(got.stdout, "777\n");
    assert!(
        got.stderr
            .contains("instr-count: one PMU, unpinned, unscaled"),
        "{}",
        got.stderr
    );
    assert!(
        got.argv.lines().any(|l| l == "{instructions:u}:D"),
        "{}",
        got.argv
    );
}
