//! `scripts/instr-count` (TLS-187): one exact user-mode instruction count, or a
//! refusal. A stub perf (`INSTR_COUNT_PERF`) writes a given `perf stat -v -x,`
//! output to the `-o` file, records its argv and its CPU affinity, and runs the
//! command; `INSTR_COUNT_CORE_CPUS` points at the P-core list (absent: a CPU
//! that is not hybrid). No test here runs the real perf.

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

/// A whole cpu_core count of 1000 (running = enabled), cpu_atom never ran.
const CORE_ONLY: &str = "\
# started on Tue Dec  1 00:52:21 2026

cpu_core/instructions/u: 1000 5000000 5000000
1000,,cpu_core/instructions/u,5000000,100.00,,
<not counted>,,cpu_atom/instructions/u,0,0.00,,
";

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

/// A whole P-core count prints one integer on stdout and its method on stderr;
/// the command's own stdout goes to stderr; perf runs pinned to the listed
/// P-cores (CPU 0 here, which every host has), unscaled, with -v, both PMUs in
/// pinned groups. A count on cpu_atom is work that left the pin: refused.
///
/// Planned proofs (TLS-187; to run after the build freeze, then record here):
/// - drop the `cpu_atom` refusal (`refuse "work ran on an E-core..."`) -> the
///   atom case prints 2000 (red); restore, green.
/// - `pin=()` in the hybrid branch -> the affinity is the host's whole list,
///   not `0` (red); restore, green.
#[test]
fn instr_count_counts_pinned_and_refuses_e_core_work() {
    let dir = tempfile::tempdir().unwrap();
    let got = run(dir.path(), Some("0\n"), CORE_ONLY, &["echo", "hello"]);
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(got.stdout, "1000\n");
    assert!(
        got.stderr
            .contains("instr-count: pinned to 0, cpu_core+cpu_atom, unscaled"),
        "{}",
        got.stderr
    );
    assert!(got.stderr.contains("hello"), "{}", got.stderr);
    assert_eq!(got.affinity.trim(), "Cpus_allowed_list:\t0");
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

    let atom = CORE_ONLY.replace(
        "<not counted>,,cpu_atom/instructions/u,0,0.00,,",
        "cpu_atom/instructions/u: 1000 5000000 2500000\n1000,,cpu_atom/instructions/u,2500000,50.00,,",
    );
    let got = run(dir.path(), Some("0\n"), &atom, &["true"]);
    assert_eq!(got.code, Some(3), "{}", got.stderr);
    assert!(got.stdout.is_empty(), "{}", got.stdout);
    assert!(
        got.stderr.contains("work ran on an E-core"),
        "{}",
        got.stderr
    );
}

/// A cpu_core counter that ran less than it was enabled (a rival pinned perf
/// user took it for part of the run) is refused, judged on perf -v's exact
/// nanoseconds. A whole count whose CSV percent perf cut to 99 still counts
/// (the TLS-143 shape), so the CSV percent is never the check.
///
/// Planned proofs: drop the `enabled - running > skew_ns` refusal -> the
/// rival case prints 1000 (red); restore, green. Judging the CSV percent
/// instead (refuse under 100) -> the 99 case refuses (red); restore, green.
#[test]
fn instr_count_refuses_a_counter_that_ran_less_than_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let rival = "\
cpu_core/instructions/u: 1000 5000000 4500000
1000,,cpu_core/instructions/u,4500000,90.00,,
<not counted>,,cpu_atom/instructions/u,0,0.00,,
";
    let got = run(dir.path(), Some("0\n"), rival, &["true"]);
    assert_eq!(got.code, Some(3), "{}", got.stderr);
    assert!(got.stdout.is_empty(), "{}", got.stdout);
    assert!(
        got.stderr.contains("ns less than it was enabled"),
        "{}",
        got.stderr
    );

    // Within the allowance, the CSV cut to 99: whole.
    let cut = "\
cpu_core/instructions/u: 1000 5000000 4999000
1000,,cpu_core/instructions/u,4999000,99.00,,
<not counted>,,cpu_atom/instructions/u,0,0.00,,
";
    let got = run(dir.path(), Some("0\n"), cut, &["true"]);
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(got.stdout, "1000\n");
}

/// `<not counted>` is healthy for cpu_atom and a refusal for cpu_core;
/// `<not supported>`, an event missing from perf's output, a cpu_core count
/// without its -v enabled time, and a -v line that disagrees with its row are
/// refused, never read as 0.
///
/// Planned proof: take `<not supported>` as 0 (skip the `^[0-9]+$` check for
/// cpu_core) -> the not-supported case exits 0 (red); restore, green.
#[test]
fn instr_count_refuses_what_is_not_a_count() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            "<not counted>,,cpu_core/instructions/u,0,0.00,,\n<not counted>,,cpu_atom/instructions/u,0,0.00,,\n",
            "cpu_core/instructions/u was <not counted>",
        ),
        (
            "<not supported>,,cpu_core/instructions/u,0,0.00,,\n<not counted>,,cpu_atom/instructions/u,0,0.00,,\n",
            "reads <not supported>",
        ),
        (
            "cpu_core/instructions/u: 1000 5000000 5000000\n1000,,cpu_core/instructions/u,5000000,100.00,,\n",
            "cpu_atom/instructions/u is missing",
        ),
        (
            "1000,,cpu_core/instructions/u,5000000,100.00,,\n<not counted>,,cpu_atom/instructions/u,0,0.00,,\n",
            "no enabled time",
        ),
        (
            "cpu_core/instructions/u: 999 5000000 5000000\n1000,,cpu_core/instructions/u,5000000,100.00,,\n<not counted>,,cpu_atom/instructions/u,0,0.00,,\n",
            "disagrees with its row",
        ),
    ];
    for (perf_out, why) in cases {
        let got = run(dir.path(), Some("0\n"), perf_out, &["true"]);
        assert_eq!(got.code, Some(3), "{why}: {}", got.stderr);
        assert!(got.stdout.is_empty(), "{why}: {}", got.stdout);
        assert!(got.stderr.contains(why), "{why}: {}", got.stderr);
    }
}

/// A command that fails gives no number (exit 4, its code named).
///
/// Planned proof: drop the `rc != 0` check -> prints 1000 (red); restore, green.
#[test]
fn instr_count_gives_no_number_for_a_failed_command() {
    let dir = tempfile::tempdir().unwrap();
    let got = run(dir.path(), Some("0\n"), CORE_ONLY, &["false"]);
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
    let plain = "\
instructions:u: 777 5000000 5000000
777,,instructions:u,5000000,100.00,,
";
    let got = run(dir.path(), None, plain, &["true"]);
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
