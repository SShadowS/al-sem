//! The CDO gate's scripts cannot pass on nothing (TLS-10): `scripts/cdo-speed`
//! fails when a timed call fails (a wrong workspace once made every call exit 1
//! in 0.01 s on both sides, and the phase printed PASS on the ratios of those
//! failures), and `scripts/cdo-gate` fails a test phase that ran no test.

/// ⟨TLS-357⟩ The grammar clone every run of THIS checkout's cdo-speed or cdo-gate gets: a
/// path under `/dev/null`, never a git folder, so no such run reads the host's clone (its
/// fallback, the main checkout's `tree-sitter-al`, differs between server1, the gate
/// container and GitHub CI). A run that derives a grammar is refused the same way on every
/// host; a test that needs one runs on a throwaway checkout with its own clone (`Throwaway`).
const NO_HOST_GRAMMAR: &str = "/dev/null/no-host-grammar";

/// ⟨TLS-89⟩ A cdo-speed run takes the CDO slot timed before it times: give it a
/// slot of its own under `dir` (never the tentacle's, never an inherited hold's
/// token), no memory floor, and build names no real process has (a peer lane's
/// build must not hold it up).
fn private_slot<'a>(
    cmd: &'a mut std::process::Command,
    dir: &std::path::Path,
) -> &'a mut std::process::Command {
    // TLS-135: its own process group, ended with the test (cdo_slot::owned).
    // ⟨TLS-322⟩ On x86-64: a timed slot is refused elsewhere.
    crate::on_host(crate::cdo_slot::owned(cmd), "x86_64")
        .env("CDO_SLOT_DIR", dir.join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        .env("CDO_SLOT_POLL_S", "1")
        .env("CDO_SLOT_BUILD_NAMES", "tls89-none")
        .env("CDO_SLOT_BUILD_SCRIPTS", "tls89-none")
        // TLS-83: no instruction counting unless a test asks for it (a real
        // perf on the stub servers adds 0.2 s a call and reads nothing useful).
        .env("CDO_SPEED_INSTR", "0")
}

/// The speed gate pointed at an empty workspace, both sides this build's
/// `alsem` (`--base-exe`/`--head-exe`: no build, no git): the first timed
/// call exits 1, and the gate fails (exit 1) naming the call, its exit code
/// and its stderr, and never prints PASS.
///
/// Mutation: drop the non-zero exit check in `run_round` -> every call is
/// timed, the ratios of the failures pass, PASS and exit 0.
///
/// TLS-89: with no hold to share it takes the (private) slot itself, timed.
/// Mutation (2026-11-18): `timed_hold` returning early with no CDO_SLOT_TOKEN
/// (its first form) -> no "taken by cdo-speed" (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_gate_fails_when_a_timed_call_fails() {
    let ws = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_alsem");
    let run = private_slot(&mut crate::clean_env::command("python3"), out.path())
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(ws.path())
        .args(["--base-exe", exe, "--head-exe", exe, "--out"])
        .arg(out.path())
        .env("ALSEM_SPEED_CACHE", out.path().join("cache"))
        // TLS-65/TLS-76: no wait for a calm machine (the test's own load is no issue).
        .env("CDO_SPEED_CALM_PRESSURE", "100")
        .output()
        .expect("spawn python3 scripts/cdo-speed");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.status.code(), Some(1), "{text}");
    assert!(
        text.contains("FAIL: r0.1 build (alsem_explain) on base exited 1"),
        "{text}"
    );
    assert!(text.contains("  | "), "the call's stderr: {text}");
    assert!(!text.contains("cdo-speed: PASS"), "{text}");
    // TLS-89 (review r1, sol): with no hold to share, it takes the slot itself, timed.
    assert!(
        text.contains("cdo-slot: taken by cdo-speed (cdo-speed timing)")
            && text.contains("cdo-slot: timed by cdo-speed (cdo-speed timing)"),
        "{text}"
    );
}

/// ⟨TLS-89⟩ Inside a hold (its token), cdo-speed marks it timed before its first
/// timed call; a build still running when the wait ends stops it there: exit 2,
/// "timed nothing", no server started. The stand-in build is bash through a symlink
/// named `t89g<test pid>` (unique: `pgrep -x` sees the whole machine), matched by
/// `cdo-slot`'s `pgrep -x` (CDO_SLOT_BUILD_NAMES).
///
/// Mutation (2026-11-18): the `timed_hold(repo)` call dropped from `main` -> the
/// warm-up starts beside the build (exit 1 on the empty workspace, "round 0") (red).
#[cfg(target_os = "linux")]
#[test]
fn speed_gate_times_nothing_beside_a_build() {
    let ws = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_alsem");
    let slot = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");
    let fake_name = format!("t89g{}", std::process::id());
    let fake = out.path().join(&fake_name);
    // A symlink (its process name is the link's): a copy can fail to exec with
    // "Text file busy" while another test thread forks.
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    // Reaped on any exit, a panic included (a leaked stand-in would hold up
    // later runs).
    // One process: the builtin `read` waits on a pipe nobody writes, so killing
    // it leaves no `sleep` child holding the test's output (a nextest leak).
    let build = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(&mut crate::clean_env::command(&fake))
            .args(["-c", "read -t 600 _ || true"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let holder = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(std::process::Command::new("sleep").arg("600"))
            .spawn()
            .unwrap(),
    );
    let held = crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .args([slot, "acquire", "gate", "test hold", "--bind"])
        .arg(holder.0.id().to_string())
        .env("CDO_SLOT_DIR", out.path().join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        .env("CDO_SLOT_TOKEN", "tok-speed")
        .output()
        .unwrap();
    // ⟨TLS-322⟩ On x86-64: elsewhere it refuses with the same exit before any drain.
    let mut speed = crate::clean_env::command("python3");
    let run = crate::on_host(crate::cdo_slot::owned(&mut speed), "x86_64")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(ws.path())
        .args(["--base-exe", exe, "--head-exe", exe, "--out"])
        .arg(out.path())
        .env("ALSEM_SPEED_CACHE", out.path().join("cache"))
        .env("CDO_SPEED_CALM_PRESSURE", "100")
        .env("CDO_SLOT_DIR", out.path().join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        .env("CDO_SLOT_POLL_S", "1")
        .env("CDO_SLOT_TOKEN", "tok-speed")
        .env("CDO_SLOT_BUILD_NAMES", &fake_name)
        .env("CDO_SLOT_BUILD_SCRIPTS", "tls89-none")
        .env("CDO_SLOT_TIMED_WAIT_S", "1")
        .output()
        .expect("spawn python3 scripts/cdo-speed");
    let build_pid = build.0.id().to_string();
    drop(build);
    drop(holder);
    assert!(held.status.success(), "{held:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.status.code(), Some(2), "{text}");
    assert!(text.contains("timed nothing"), "{text}");
    let drain = text
        .lines()
        .find(|l| l.contains("--timed refused: build processes still running after 1 s: "))
        .unwrap_or_else(|| panic!("no drain refusal: {text}"));
    assert!(drain.contains(&build_pid), "{build_pid}: {drain}");
    assert!(!text.contains("round 0"), "{text}");
}

/// TLS-25: `--rounds` outside 1 to 5 (there are 5 round routines) is refused
/// at once, as a usage error naming the limit, before any server starts. The
/// same setup as above: with a valid count the gate would start both servers
/// and fail the warm-up (exit 1, "round 0"), so exit 2 and no "round 0" show
/// the refusal came first. `--rounds 5` is the precondition: it starts.
///
/// Mutation (2026-11-12): drop the range check in `main` -> `--rounds 6`
/// starts the servers, fails the warm-up on the empty workspace (exit 1);
/// FAIL. Restored, passes.
#[cfg(target_os = "linux")]
#[test]
fn speed_gate_refuses_more_rounds_than_routines() {
    let ws = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_alsem");
    let run = |rounds: &str| {
        let r = private_slot(&mut crate::clean_env::command("python3"), out.path())
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg(ws.path())
            .args([
                "--base-exe",
                exe,
                "--head-exe",
                exe,
                "--rounds",
                rounds,
                "--out",
            ])
            .arg(out.path())
            .env("ALSEM_SPEED_CACHE", out.path().join("cache"))
            // TLS-65 (Fable r1)/TLS-76: no wait for a calm machine, which on a busy
            // box would hold the valid run for 10 min.
            .env("CDO_SPEED_CALM_PRESSURE", "100")
            .output()
            .expect("spawn python3 scripts/cdo-speed");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&r.stdout),
            String::from_utf8_lossy(&r.stderr)
        );
        (r.status.code(), text)
    };
    let (code, text) = run("5");
    assert_eq!(code, Some(1), "precondition: 5 rounds start: {text}");
    assert!(text.contains("round 0"), "precondition: {text}");
    for bad in ["6", "0"] {
        let (code, text) = run(bad);
        assert_eq!(code, Some(2), "--rounds {bad}: {text}");
        assert!(text.contains("give 1 to 5"), "--rounds {bad}: {text}");
        assert!(
            !text.contains("round 0"),
            "--rounds {bad}: nothing started: {text}"
        );
    }
}

/// `cdo-gate --summary=<run>` on a run folder written by hand (no speed
/// phase): every test phase exited 0. With each phase passing tests, PASS and
/// exit 0 (the precondition); with `lsp` exiting 0 on "0 passed" (a filter
/// that matches nothing), the gate fails, naming it "no test ran".
///
/// Mutation: drop the zero-test rule in `summarize` -> `lsp` is ok, PASS.
#[cfg(unix)]
#[test]
fn cdo_gate_fails_a_phase_that_ran_no_test() {
    let phases = [
        "program_resolve_harness",
        "lsp",
        "l4_summary_differential",
        "lib_cdo",
        "output_cdo",
        "output_cdo_impact",
    ];
    let summary = |zero: Option<&str>| {
        let run = tempfile::tempdir().unwrap();
        // A run that ran the impact ratchets as their own phase (TLS-19).
        std::fs::write(run.path().join("split-impact"), "").unwrap();
        for p in phases {
            let n = if zero == Some(p) { 0 } else { 3 };
            std::fs::write(run.path().join(format!("{p}.status")), "0 1\n").unwrap();
            std::fs::write(
                run.path().join(format!("{p}.log")),
                format!(
                    "    1 test result: ok. {n} passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.01s\n"
                ),
            )
            .unwrap();
        }
        let out = crate::clean_env::command("bash")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg(format!("--summary={}", run.path().display()))
            .output()
            .expect("spawn bash scripts/cdo-gate");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let (code, text) = summary(None);
    assert_eq!(code, Some(0), "precondition: {text}");
    assert!(text.contains("cdo-gate: PASS"), "precondition: {text}");
    let (code, text) = summary(Some("lsp"));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.lines()
            .any(|l| l.contains(" lsp ") && l.contains("FAILED (no test ran)")),
        "{text}"
    );
    assert!(text.contains("cdo-gate: FAIL"), "{text}");
}

/// TLS-58: `cdo-gate --only <phases>`, the pre-submit subset.
/// - `--dry-run` names exactly the subset's build targets and phases, and
///   never the speed check;
/// - an unknown phase (`speed`, a typo) and a repeated one stop it
///   with exit 2 (a typo must not run a smaller check than asked for);
/// - the summary of a subset run judges only its phases (the run folder's
///   `only` file): with statuses for those two alone it PASSes, and its
///   verdict says SUBSET; the same folder without the `only` file FAILs on
///   the full gate's missing phases (the precondition that the list decides).
///
/// Mutation: `summarize` ignoring the `only` file -> the subset run FAILs
/// ("missing" for the phases it never ran).
#[cfg(unix)]
#[test]
fn cdo_gate_only_runs_and_judges_just_its_subset() {
    let gate = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate");
    let run = |args: &[&str]| {
        let out = crate::clean_env::command("bash")
            .arg(gate)
            .args(args)
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .output()
            .expect("spawn bash scripts/cdo-gate");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let (code, text) = run(&["--only", "harness,l4", "--dry-run"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(
            "build: cargo test --profile cdo --no-run --test program_resolve_harness --test l4_summary_differential\n"
        ),
        "only the subset's targets: {text}"
    );
    assert!(
        text.contains(
            "phases, one after another: program_resolve_harness l4_summary_differential\n"
        ),
        "{text}"
    );
    // ⟨TLS-524⟩ In a small container the steps that the gate really builds in, in order.
    let small = tempfile::tempdir().unwrap();
    std::fs::write(small.path().join("memory.max"), "20401094656\n").unwrap();
    let out = crate::clean_env::command("bash")
        .args([gate, "--only", "harness,output,lib", "--dry-run"])
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .env("CDO_GATE_CGROUP", small.path())
        .output()
        .expect("spawn bash scripts/cdo-gate");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let steps: Vec<&str> = (text.lines())
        .filter_map(|l| l.strip_prefix("cdo-gate:   build: "))
        .collect();
    assert_eq!(
        steps,
        [
            "cargo test --profile cdo --no-run -p al-sem --test l4_summary_differential",
            "CARGO_BUILD_JOBS=1 cargo test --profile cdo --no-run --test program_resolve_harness \
             --test cli -p al-sem",
            "cargo test --profile cdo --no-run -p al-sem --lib",
        ],
        "{text}"
    );
    // Every phase name builds the target its phase runs (sol r1): `lib` the
    // lib (`-p al-sem --lib`, as `lib_tests`' cargo calls), `output` the cli.
    // `output` and `impact` share a target, built once (TLS-446).
    for (only, phases) in [
        ("impact", "output_cdo_impact"),
        ("output,impact", "output_cdo output_cdo_impact"),
    ] {
        let (code, text) = run(&["--only", only, "--dry-run"]);
        assert_eq!(code, Some(0), "{text}");
        assert!(
            text.contains("build: cargo test --profile cdo --no-run --test cli\n")
                && text.contains(&format!("phases, one after another: {phases}\n")),
            "{text}"
        );
    }
    let (code, text) = run(&["--only", "output,lib,lsp,l4,harness", "--dry-run"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(
            "build: cargo test --profile cdo --no-run --test cli -p al-sem --lib --test lsp \
             --test l4_summary_differential --test program_resolve_harness\n"
        ),
        "{text}"
    );
    for bad in [
        // `read` would drop a trailing empty field or a second line (sol r1).
        &["--only", "harness,"][..],
        &["--only", "harness\nspeed"],
        &["--only", "harness,impacts"],
        &["--only", "impact,impact"],
        &["--only", "speed"],
        &["--only", "l4,l4"],
        &["--only"],
        // An empty list must not fall through to the full gate (review r1).
        &["--only="],
        &["--only", ""],
        &["--only", "harness", "--only", "l4"],
    ] {
        let (code, text) = run(bad);
        assert_eq!(code, Some(2), "{bad:?} refused: {text}");
        // Refused by `--only`'s own check, not by a later one (no workspace
        // also exits 2, after a fall-through to the full gate).
        assert!(text.contains("cdo-gate: error: --only"), "{bad:?}: {text}");
    }
    let folder = |with_only: bool| {
        let dir = tempfile::tempdir().unwrap();
        if with_only {
            std::fs::write(
                dir.path().join("only"),
                "harness,l4\nprogram_resolve_harness\nl4_summary_differential\n",
            )
            .unwrap();
        }
        for p in ["program_resolve_harness", "l4_summary_differential"] {
            std::fs::write(dir.path().join(format!("{p}.status")), "0 1\n").unwrap();
            std::fs::write(
                dir.path().join(format!("{p}.log")),
                "    1 test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.01s\n",
            )
            .unwrap();
        }
        dir
    };
    let full = folder(false);
    let (code, text) = run(&[&format!("--summary={}", full.path().display())]);
    assert_eq!(
        code,
        Some(1),
        "precondition: the full gate's phases are missing: {text}"
    );
    let subset = folder(true);
    let (code, text) = run(&[&format!("--summary={}", subset.path().display())]);
    assert_eq!(code, Some(0), "the subset judges its own phases: {text}");
    assert!(
        text.contains("cdo-gate: PASS (SUBSET --only harness,l4: not a landing gate"),
        "{text}"
    );
    assert!(
        !text.contains("SPEED AND MEMORY WERE NOT CHECKED"),
        "{text}"
    );
    // An empty or cut-off list judges nothing, so it never passes (review r1).
    for cut in [
        "",
        "harness,l4\n",
        // Cut part-way: one of the two phases (sol r1).
        "harness,l4\nprogram_resolve_harness\n",
    ] {
        std::fs::write(subset.path().join("only"), cut).unwrap();
        let (code, text) = run(&[&format!("--summary={}", subset.path().display())]);
        assert_eq!(code, Some(1), "only file {cut:?}: {text}");
        assert!(text.contains("cdo-gate: FAIL (SUBSET"), "{text}");
    }
    // `--help` goes to stdout, so `cdo-gate --help | less` shows it.
    let help = crate::clean_env::command("bash")
        .args([gate, "--help"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("--only harness,l4"),
        "{help:?}"
    );
}

/// Copies cdo-gate and the scripts it runs under `--only` into `<repo>/scripts`.
#[cfg(unix)]
pub(crate) fn copy_gate_scripts(repo: &std::path::Path) {
    let scripts = repo.join("scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    for f in [
        "cdo-gate",
        "cdo-slot",
        // cdo-slot sources it (TLS-105).
        "awake-clock",
        // TLS-322: cdo-gate sources it.
        "mem-floor",
        // TLS-507: and this one, as build-host does.
        "board",
        "require-rttime",
        "cdo-speed",
        "host-suspended",
        // TLS-190: host-suspended's window modes run it.
        "suspend_log.py",
        "ir-cache-report-check",
        // TLS-199: cdo-gate sources it for clear_rewrite_switches.
        "build-entry",
        // TLS-308: cdo-gate's heal_target and cdo-speed run it.
        "target_heal.py",
    ]
    .into_iter()
    .map(String::from)
    // ⟨TLS-349⟩ cdo-slot's whole compared set.
    .chain(crate::cdo_slot::slot_files())
    {
        let f = f.as_str();
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts")
            .join(f);
        std::fs::copy(from, scripts.join(f)).unwrap();
    }
    let bin = repo.parent().unwrap().join("bin");
    own_owner_yes_folder(&scripts.join("cdo-gate"), &bin);
}

/// ⟨TLS-330⟩ Where cdo-gate looks for what kraken's host side wrote about an owner's yes.
pub(crate) const OWNER_YES_DIR: &str = "/run/kraken-secrets/owner-yes";

/// Give a test's own cdo-gate at `script` (a copy, or a link, replaced by one) the folder
/// `<bin>/owner-yes` instead, so no test reads the real one.
pub(crate) fn own_owner_yes_folder(script: &std::path::Path, bin: &std::path::Path) {
    let text = std::fs::read_to_string(script).unwrap();
    let mode = std::fs::metadata(script).unwrap().permissions();
    let real = format!("\nowner_yes_dir={OWNER_YES_DIR}\n");
    assert_eq!(text.matches(&real).count(), 1, "cdo-gate's {real}");
    let own = format!("\nowner_yes_dir='{}'\n", bin.join("owner-yes").display());
    // Never write through a link into the real script.
    std::fs::remove_file(script).unwrap();
    std::fs::write(script, text.replace(&real, &own)).unwrap();
    std::fs::set_permissions(script, mode).unwrap();
}

/// ⟨TLS-488⟩ Copy scripts/`name` (build-host, remote-gate) into a test's `repo` with a hosts file
/// of made-up machines beside that repo instead of the private one.
pub(crate) fn copy_with_own_hosts(repo: &std::path::Path, name: &str) {
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let to = repo.join("scripts").join(name);
    std::fs::copy(from.join(name), &to).unwrap();
    // ⟨TLS-494⟩ build-host asks it whether a machine is closed.
    std::fs::copy(from.join("closed-host"), repo.join("scripts/closed-host")).unwrap();
    let hosts = repo.parent().unwrap().join("hosts");
    let text = std::fs::read_to_string(&to).unwrap();
    let real = "\nhosts_file=/work/.al-sem/build-host/hosts\n";
    assert_eq!(text.matches(real).count(), 1, "{name}'s {real}");
    let own = format!("\nhosts_file='{}'\n", hosts.display());
    std::fs::write(&to, text.replace(real, &own)).unwrap();
    std::fs::write(
        hosts,
        "# made up\nserver1=build@server1.invalid\nnuc=build@nuc.invalid\n\
         gate=runner@gate-one.invalid\ngate-docker=runner@gate-two.invalid\n\
         gate-key=gate-key.invalid\n",
    )
    .unwrap();
}

/// `name` on PATH (the real tool a test's wrapper hands over to).
#[cfg(unix)]
fn real_tool(name: &str) -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {name} on PATH"))
}

/// ⟨TLS-318⟩ A throwaway checkout for the pre-submit record's change check
/// (design /work/.al-sem/tools-notes/tls318/design.md): the gate scripts and
/// `files` committed on `master`, a stub `cargo` whose first test phase runs
/// `STUB_DO` (shell; `$OUT` is a scratch folder outside the checkout), and
/// `wrap/` first on PATH for a test's own `git` or `find` wrapper. Each run
/// is `--only harness,l4` with a record folder of its own.
#[cfg(unix)]
struct Psub {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    tree: String,
}

#[cfg(unix)]
impl Drop for Psub {
    fn drop(&mut self) {
        crate::cdo_slot::teardown_slot(&self.root.join("slot"));
    }
}

#[cfg(unix)]
impl Psub {
    fn new(files: &[(&str, &str)]) -> Psub {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("repo");
        copy_gate_scripts(&repo);
        for (f, text) in files {
            let p = repo.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        crate::git::run(&repo, &["init", "-q", "-b", "master"]);
        crate::git::run(&repo, &["add", "-A"]);
        crate::git::run(&repo, &["commit", "-q", "-m", "a"]);
        let tree = String::from_utf8(crate::git::run(&repo, &["rev-parse", "HEAD^{tree}"]).stdout)
            .unwrap()
            .trim()
            .to_string();
        for d in ["stub", "wrap", "out", "ws", "target"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let cargo = root.join("stub/cargo");
        std::fs::write(
            &cargo,
            "#!/bin/sh\n\
             case \" $* \" in *' --no-run '*) ;; *)\n\
               if [ -n \"$STUB_DO\" ] && [ ! -e \"$OUT/done\" ]; then : > \"$OUT/done\"; eval \"$STUB_DO\"; fi ;;\n\
             esac\n\
             echo 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'\n",
        )
        .unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        Psub {
            _dir: dir,
            root,
            tree,
        }
    }
    fn repo(&self) -> std::path::PathBuf {
        self.root.join("repo")
    }
    fn out(&self) -> std::path::PathBuf {
        self.root.join("out")
    }
    /// `wrap/<name>`: `body` after a shebang, with `REAL` the real tool's path.
    fn wrap(&self, name: &str, shell: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.root.join("wrap").join(name);
        let real = real_tool(name);
        std::fs::write(
            &p,
            format!("#!/bin/{shell}\nREAL='{}'\n{body}", real.display()),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    /// A commit on branch `name` off master: `files` written, then back on master.
    fn side_branch(&self, name: &str, files: &[(&str, &str)]) {
        let repo = self.repo();
        crate::git::run(&repo, &["checkout", "-q", "-b", name]);
        for (f, text) in files {
            let p = repo.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        crate::git::run(&repo, &["add", "-A"]);
        crate::git::run(&repo, &["commit", "-q", "-m", name]);
        crate::git::run(&repo, &["checkout", "-q", "master"]);
    }
    /// One gate run, which must exit 0; its stdout and stderr.
    fn gate(&self, env: &[(&str, &str)]) -> String {
        let out = self
            .gate_command(env, false)
            .output()
            .expect("spawn bash scripts/cdo-gate");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(0), "{text}");
        text
    }
    /// The command of one gate run; `fd9`: started with a descriptor 9 open,
    /// as land starts it with its lock descriptors.
    fn gate_command(&self, env: &[(&str, &str)], fd9: bool) -> std::process::Command {
        let path = format!(
            "{}:{}:{}",
            self.root.join("wrap").display(),
            self.root.join("stub").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut cmd = crate::clean_env::command("bash");
        cmd.env("CDO_SLEEP_LOG", self.root.join("sleep.jsonl"))
            .env("CARGO_TARGET_DIR", self.root.join("target"));
        for (k, v) in env {
            cmd.env(k, v);
        }
        if fd9 {
            cmd.args(["-c", "exec 9>>\"$OUT/fd9\" && exec bash \"$@\"", "bash"]);
        }
        crate::cdo_slot::owned(&mut cmd)
            .current_dir(self.repo())
            .arg(self.repo().join("scripts/cdo-gate"))
            .args(["--only", "harness,l4"])
            .arg(self.root.join("ws"))
            .env("PATH", path)
            .env("HOME", self.root.join("stub"))
            .env("OUT", self.out())
            .env("CDO_SLOT_DIR", self.root.join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_PRESUBMIT_DIR", self.root.join("presubmit"));
        cmd
    }
    /// The record for the committed tree, if any.
    fn record(&self) -> Option<String> {
        std::fs::read_to_string(self.root.join("presubmit").join(&self.tree)).ok()
    }
    fn status(&self) -> String {
        String::from_utf8(crate::git::run(&self.repo(), &["status", "--porcelain"]).stdout).unwrap()
    }
}

/// ⟨TLS-507⟩ What a cdo-gate on its own tells kraken's board: the wait for the slot, the run
/// and its end, with its exit code; nothing for an info mode or a gate a landing started; and
/// no kraken changes its output or exit. A TERM while it waits for the slot is no exit 0.
#[cfg(target_os = "linux")]
#[test]
fn cdo_gate_tells_the_board_where_it_is() {
    use crate::board::{Kraken, said, same_with_any_kraken};
    let run = |k: Kraken, env: &[(&str, &str)]| {
        let fx = Psub::new(&[]);
        let wrap = fx.root.join("wrap");
        let mut cmd = fx.gate_command(env, false);
        // The stand-in's PATH has no `stub` (the fixture's cargo): give it a place there too.
        std::fs::copy(fx.root.join("stub/cargo"), wrap.join("cargo")).unwrap();
        let out = cmd.envs(k.install(&wrap)).output().unwrap();
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        let text = text.replace(fx.root.to_str().unwrap(), "");
        (out.status.code(), text, said(&wrap), fx)
    };
    let (code, text, (key, lines), fx) = run(Kraken::Slow, &[]);
    assert_eq!(code, Some(0), "{text}");
    let logs = fx.root.join("target/cdo-gate-logs");
    assert!(!key.is_empty() && logs.join(&key).is_dir(), "{key}: {text}");
    let at = |end: &str| {
        ["waiting", "running", end].map(|s| match s.split_once(' ') {
            Some((s, exit)) => format!("testing {s} --where laptop --exit {exit}"),
            None => format!("testing {s} --where laptop"),
        })
    };
    assert_eq!(lines, at("ended 0"));
    // A red phase.
    let (code, text, (_, lines), _fx) = run(Kraken::Works, &[("STUB_DO", "exit 1")]);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(lines, at("ended 1"));

    // It waits for the slot (another owner's), and a TERM ends it there.
    let fx = Psub::new(&[]);
    let wrap = fx.root.join("wrap");
    let slot = fx.repo().join("scripts/cdo-slot");
    std::fs::write(&slot, "#!/bin/bash\n[ \"$1\" != acquire ] || sleep 5\n").unwrap();
    let mut cmd = fx.gate_command(&[], false);
    let mut child = cmd.envs(Kraken::Works.install(&wrap)).spawn().unwrap();
    let t0 = std::time::Instant::now();
    while said(&wrap).1.is_empty() {
        assert!(t0.elapsed().as_secs() < 60, "it never waited");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    // SAFETY: TERM to the gate this test started, and to it alone.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    assert!(!child.wait().unwrap().success());
    let (_, lines) = said(&wrap);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1].starts_with("testing ended ") && !lines[1].ends_with(" 0"),
        "{lines:?}"
    );

    // An info mode says nothing.
    let fx = Psub::new(&[]);
    let wrap = fx.root.join("wrap");
    let mut cmd = fx.gate_command(&[], false);
    cmd.arg("--dry-run").envs(Kraken::Works.install(&wrap));
    assert!(cmd.output().unwrap().status.success());
    assert_eq!(said(&wrap).1, [""; 0]);

    same_with_any_kraken(|k| {
        let (code, text, (_, lines), _fx) = run(k, &[]);
        // What the memory sampler caught of so short a run is chance.
        let chance = |l: &&str| l.contains("MiB") || l.contains("memory");
        let text: Vec<&str> = text.lines().filter(|l| !chance(l)).collect();
        (code, text.join("\n"), lines)
    });
}

/// ⟨TLS-512⟩ cdo-gate tests the grammar its checkout names, or nothing: a clone at another
/// commit, a changed file in it (the build would take that one), or one git does not compare is
/// refused before the build. A change made during the run fails
/// it. ⟨TLS-517⟩ With the variable unset it checks the worktrees' shared folder, as the build
/// does, and leaves the variable alone: cargo takes a new value for a reason to build again.
#[cfg(target_os = "linux")]
#[test]
fn cdo_gate_tests_only_the_grammar_its_checkout_names() {
    let mut fx = Psub::new(&[]);
    let (repo, g) = (fx.repo(), fx.root.join("grammar"));
    std::fs::create_dir(&g).unwrap();
    crate::git::run(&g, &["init", "-q", "-b", "main"]);
    let named = crate::grammar_commit(&g, "one", "t");
    let other = crate::grammar_commit(&g, "two", "t");
    crate::git::run(&g, &["checkout", "-q", "--detach", &named]);
    std::fs::write(repo.join("tree-sitter-al.commit"), format!("{named}\n")).unwrap();
    crate::git::run(&repo, &["add", "tree-sitter-al.commit"]);
    crate::git::run(&repo, &["commit", "-q", "-m", "the file"]);
    let tree = crate::git::run(&repo, &["rev-parse", "HEAD^{tree}"]).stdout;
    fx.tree = String::from_utf8(tree).unwrap().trim().to_owned();

    let clone = g.to_str().unwrap();
    let refused = |why: &str| {
        let env = [("TREE_SITTER_AL_PATH", clone), ("STUB_DO", ":")];
        let out = fx.gate_command(&env, false).output().unwrap();
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert_eq!(out.status.code(), Some(1), "{why}: {text}");
        assert!(text.contains(why), "{why}: {text}");
        assert!(!fx.out().join("done").exists(), "a phase ran: {text}");
    };
    let shared = repo.join(".git/grammar").join(&named);
    let shared = shared.to_str().unwrap();
    crate::git::run(&g, &["checkout", "-q", "--detach", &other]);
    refused(&format!(
        "is at {}, but this checkout names {}: run git -C {clone} worktree add --detach {shared} {named}, then",
        &other[..12],
        &named[..12]
    ));
    crate::git::run(&g, &["checkout", "-q", "--detach", &named]);
    std::fs::write(g.join("src/parser.c"), "edited").unwrap();
    refused("has changed files ( M src/parser.c)");
    let hide = ["update-index", "--assume-unchanged", "src/parser.c"];
    crate::git::run(&g, &hide);
    refused("a tracked file git does not compare");
    crate::git::run(&g, &["update-index", "--no-assume-unchanged", hide[2]]);
    std::fs::write(g.join("src/parser.c"), "one").unwrap();

    let edit = "echo x >> \"$TREE_SITTER_AL_PATH/src/parser.c\"";
    let env = [("TREE_SITTER_AL_PATH", clone), ("STUB_DO", edit)];
    let out = fx.gate_command(&env, false).output().unwrap();
    let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("FAIL: the grammar changed during the run: the grammar folder")
            && !text.contains("cdo-gate: PASS")
            && fx.record().is_none(),
        "{text}"
    );
    std::fs::write(g.join("src/parser.c"), "one").unwrap();
    let text = fx.gate(&[("TREE_SITTER_AL_PATH", clone)]);
    assert!(fx.record().is_some(), "{text}");

    // The command the refusal names, then no variable, with a clone of the checkout's own at
    // another commit: it passes, so the shared folder is the one that was checked.
    crate::git::run(&g, &["worktree", "add", "-q", "--detach", shared, &named]);
    let own = repo.join("tree-sitter-al");
    crate::git::run(&repo, &["clone", "-q", clone, own.to_str().unwrap()]);
    crate::git::run(&own, &["checkout", "-q", "--detach", &other]);
    std::fs::remove_file(fx.out().join("done")).unwrap();
    let saw = "echo \"$TREE_SITTER_AL_PATH\" > \"$OUT/saw\"";
    let text = fx.gate(&[("TREE_SITTER_AL_PATH", ""), ("STUB_DO", saw)]);
    let saw = std::fs::read_to_string(fx.out().join("saw")).unwrap();
    assert_eq!(saw.trim(), "", "{text}");

    // A checkout from before the file: its stamp.
    crate::git::run(&repo, &["rm", "-q", "tree-sitter-al.commit"]);
    crate::stamp_grammar(&repo, &named[..8], "t");
    crate::git::run(&repo, &["add", "src", "crates"]);
    crate::git::run(&repo, &["commit", "-q", "-m", "a stamp"]);
    fx.gate(&[("TREE_SITTER_AL_PATH", clone)]);
    std::fs::remove_file(fx.out().join("done")).unwrap();
    crate::git::run(&g, &["checkout", "-q", "--detach", &other]);
    refused("but this checkout names");
}

/// ⟨TLS-318⟩ T1 (E1): a tracked file edited and restored with `cp -p` (its
/// mtime kept) during a phase: no record, and the message names the file.
/// Proof: proofs.md "R1 ctime".
#[cfg(unix)]
#[test]
fn presubmit_record_refuses_a_cp_p_restore() {
    let fx = Psub::new(&[]);
    let f = fx.repo().join("scripts/require-rttime");
    let before = std::fs::metadata(&f).unwrap().modified().unwrap();
    let act = format!(
        "cp -p '{0}' \"$OUT/f.bak\"; echo x >> '{0}'; cp -p \"$OUT/f.bak\" '{0}'",
        f.display()
    );
    let text = fx.gate(&[("STUB_DO", &act)]);
    assert!(fx.out().join("done").exists(), "the stub ran: {text}");
    assert_eq!(
        std::fs::metadata(&f).unwrap().modified().unwrap(),
        before,
        "precondition: the mtime is kept"
    );
    assert_eq!(fx.status(), "", "precondition: clean at the end");
    assert!(
        text.contains(
            "no pre-submit record: scripts/require-rttime changed during the run (ctime)"
        ),
        "{text}"
    );
    assert_eq!(fx.record(), None, "{text}");
}

/// ⟨TLS-318⟩ T2 (E2), the card's A-B-A: a phase checks out B (which only adds
/// `tests/fixtures/b/x.al`), sees it, and checks out master again. Clean at
/// both ends, same tree, no tracked file touched: no record. Control: a B that
/// also edits a tracked file, no record either. Proof: proofs.md "R1 dirs".
#[cfg(unix)]
#[test]
fn presubmit_record_refuses_an_a_b_a_checkout() {
    let fx = Psub::new(&[("tests/fixtures/a.al", "a\n")]);
    fx.side_branch("b", &[("tests/fixtures/b/x.al", "b\n")]);
    fx.side_branch(
        "b2",
        &[
            ("tests/fixtures/b/x.al", "b\n"),
            ("tests/fixtures/a.al", "a2\n"),
        ],
    );
    let repo = fx.repo();
    for branch in ["b", "b2"] {
        let _ = std::fs::remove_file(fx.out().join("done"));
        let _ = std::fs::remove_file(fx.out().join("aba"));
        let act = format!(
            "git -C '{0}' checkout -q {branch}; [ -e '{0}/tests/fixtures/b/x.al' ] && echo 'saw B' >> \"$OUT/aba\"; git -C '{0}' checkout -q master",
            repo.display()
        );
        let text = fx.gate(&[("STUB_DO", &act)]);
        assert_eq!(
            std::fs::read_to_string(fx.out().join("aba")).unwrap_or_default(),
            "saw B\n",
            "{branch}: the phase saw B: {text}"
        );
        assert_eq!(fx.status(), "", "{branch}: clean at the end");
        let tree = String::from_utf8(crate::git::run(&repo, &["rev-parse", "HEAD^{tree}"]).stdout)
            .unwrap();
        assert_eq!(tree.trim(), fx.tree, "{branch}: A's tree at the end");
        assert!(text.contains("no pre-submit record"), "{branch}: {text}");
        assert_eq!(fx.record(), None, "{branch}: {text}");
    }
}

/// ⟨TLS-318⟩ T2b (E2): an empty untracked `tests/fixtures/b/` before the run
/// (git status never lists it); a phase adds and removes `b/x.al` and leaves
/// `b/`, so only `b/`'s own ctime moves: no record. Review r1 (sol, Fable): the
/// same beside a literally named, ignored `tests/fixtures/[ab]/`, whose prune
/// must not read as the glob that matches `b/`. Proofs: proofs.md "R1
/// untracked dirs", "r1 literal prune".
#[cfg(unix)]
#[test]
fn presubmit_record_refuses_an_entry_added_and_removed_in_an_untracked_folder() {
    for glob in [false, true] {
        let mut files = vec![("tests/fixtures/a.al", "a\n")];
        if glob {
            files.push((".gitignore", "/tests/fixtures/\\[ab\\]/\n"));
        }
        let fx = Psub::new(&files);
        if glob {
            let ab = fx.repo().join("tests/fixtures/[ab]");
            std::fs::create_dir(&ab).unwrap();
            std::fs::write(ab.join("x"), "x\n").unwrap();
            let ignored = String::from_utf8(
                crate::git::run(
                    &fx.repo(),
                    &["ls-files", "-o", "-i", "--directory", "--exclude-standard"],
                )
                .stdout,
            )
            .unwrap();
            assert_eq!(ignored, "tests/fixtures/[ab]/\n", "precondition: ignored");
        }
        presubmit_untracked_folder_case(&fx, glob);
    }
}

#[cfg(unix)]
fn presubmit_untracked_folder_case(fx: &Psub, glob: bool) {
    let b = fx.repo().join("tests/fixtures/b");
    std::fs::create_dir(&b).unwrap();
    assert_eq!(
        fx.status(),
        "",
        "precondition ({glob}): the empty folder reads clean"
    );
    let act = format!(
        "echo b > '{0}/x.al'; [ -e '{0}/x.al' ] && echo 'saw B' >> \"$OUT/aba\"; rm '{0}/x.al'",
        b.display()
    );
    let text = fx.gate(&[("STUB_DO", &act)]);
    assert_eq!(
        std::fs::read_to_string(fx.out().join("aba")).unwrap_or_default(),
        "saw B\n",
        "({glob}) {text}"
    );
    assert!(b.is_dir(), "b/ is left in place");
    assert!(
        text.contains("no pre-submit record: tests/fixtures/b changed during the run (ctime)"),
        "({glob}) {text}"
    );
    assert_eq!(fx.record(), None, "({glob}) {text}");
}

/// The comment that marks the watcher's code in its argv.
#[cfg(unix)]
const TOP_WATCH_MARK: &str = "cdo-gate top watch";

/// Shell for a stub: waits up to 10 s for `repo`'s watcher to have its inotify
/// descriptor, and sets `w` to its /proc folder ("" if none came).
#[cfg(unix)]
fn wait_for_watch(repo: &std::path::Path) -> String {
    format!(
        "w=''; end=$(($(date +%s) + 10)); while [ -z \"$w\" ] && [ $(date +%s) -lt $end ]; do \
           for p in $(pgrep -x python3); do f=/proc/$p/cmdline; \
             tr '\\0' '\\n' < \"$f\" 2>/dev/null | grep -qF '{TOP_WATCH_MARK}' && \
             tr '\\0' '\\n' < \"$f\" 2>/dev/null | grep -qxF '{0}' && \
             ls -l \"/proc/$p/fd\" 2>/dev/null | grep -q inotify && w=/proc/$p; \
           done; [ -n \"$w\" ] || sleep 0.05; \
         done; ",
        repo.display()
    )
}

/// The PIDs of TLS-438's top-folder watchers started for `repo`.
#[cfg(unix)]
fn top_watchers(repo: &std::path::Path) -> Vec<String> {
    let want = repo.to_string_lossy().into_owned();
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let c = std::fs::read(e.path().join("cmdline")).ok()?;
            let args: Vec<_> = c.split(|b| *b == 0).map(String::from_utf8_lossy).collect();
            (args.iter().any(|a| a.contains(TOP_WATCH_MARK)) && args.iter().any(|a| *a == want))
                .then(|| e.file_name().to_string_lossy().into_owned())
        })
        .collect()
}

/// Waits up to 10 s for every watcher of `repo` to end.
#[cfg(unix)]
fn assert_no_watcher_left(repo: &std::path::Path, why: &str) {
    for _ in 0..100 {
        if top_watchers(repo).is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{why}: a watcher was left behind: {:?}", top_watchers(repo));
}

/// ⟨TLS-438⟩ An entry made and removed in the checkout's top folder during a
/// phase moves only `.`'s ctime: no record, and the refusal names the entry
/// (the watcher's events). The watcher is gone after the run, and after a
/// SIGKILL of the gate itself, where no trap runs, and it keeps none of the
/// gate's descriptors; an entry made at once after the watcher starts is named
/// (the gate waits for the watch). Proofs: names dropped from the message; no
/// PR_SET_PDEATHSIG; no closerange; no wait for the watch; the kill walk
/// stopping at the innermost shell.
#[cfg(unix)]
#[test]
fn presubmit_refusal_names_an_entry_made_and_removed_at_the_top() {
    let fx = Psub::new(&[("tests/fixtures/a.al", "a\n")]);
    let repo = fx.repo();
    let act = format!(
        "{}[ -n \"$w\" ] && echo yes > \"$OUT/watching\"; echo x > '{1}/.stray'; rm '{1}/.stray'",
        wait_for_watch(&repo),
        repo.display()
    );
    let text = fx.gate(&[("STUB_DO", &act)]);
    assert!(
        fx.out().join("watching").exists(),
        "precondition: the watch was up: {text}"
    );
    assert_eq!(fx.status(), "", "clean at the end");
    assert!(
        text.contains(
            "no pre-submit record: . changed during the run (ctime): entries changed there: "
        ),
        "{text}"
    );
    assert!(
        text.contains(" create .stray") && text.contains(" delete .stray"),
        "{text}"
    );
    assert_eq!(fx.record(), None, "{text}");
    assert_no_watcher_left(&repo, "after a run");

    // An entry made at once after the watcher starts (the first `git` call
    // after its events file exists) is named too: the gate waited for the watch.
    let _ = std::fs::remove_file(fx.out().join("done"));
    std::fs::remove_dir_all(fx.root.join("target/cdo-gate-logs")).unwrap();
    fx.wrap(
        "git",
        "bash",
        &format!(
            "for e in \"$CARGO_TARGET_DIR\"/cdo-gate-logs/*/psub/top-events; do \
               if [ -e \"$e\" ] && mkdir \"$OUT/early\" 2>/dev/null; then \
                 echo x > '{0}/.early'; rm '{0}/.early'; fi; \
             done; exec \"$REAL\" \"$@\"\n",
            repo.display()
        ),
    );
    let text = fx.gate(&[]);
    assert!(
        fx.out().join("early").is_dir(),
        "precondition: the early entry was made: {text}"
    );
    assert!(
        text.contains(" create .early") && text.contains(" delete .early"),
        "{text}"
    );
    assert_no_watcher_left(&repo, "after the early run");
    std::fs::remove_file(fx.root.join("wrap/git")).unwrap();

    // A SIGKILL of the gate's own shell (the watcher's parent): every ancestor
    // of the stub running this fixture's cdo-gate, so the main shell too. Its
    // own process group and output files: the gate's other children (the
    // memory sampler) outlive it and would hold pipes open; the group is
    // killed at the end.
    let _ = std::fs::remove_file(fx.out().join("done"));
    let kill = format!(
        "{0}[ -n \"$w\" ] && ls \"$w/fd\" | sort -n | xargs > \"$OUT/watchers\"; \
         [ -e /proc/$$/fd/9 ] && echo yes > \"$OUT/stub-fd9\"; \
         p=$PPID; k=''; n=0; while [ \"$p\" -gt 1 ] && [ $n -lt 64 ]; do \
           case \"$(ps -o args= -p $p)\" in *'{1}/scripts/cdo-gate'*) k=\"$k $p\" ;; esac; \
           p=$(ps -o ppid= -p $p | tr -d ' '); n=$((n + 1)); \
         done; kill -KILL $k",
        wait_for_watch(&repo),
        repo.display()
    );
    let log = |n: &str| std::fs::File::create(fx.out().join(n)).unwrap();
    let mut child = {
        use std::os::unix::process::CommandExt;
        fx.gate_command(&[("STUB_DO", &kill)], true)
            .process_group(0)
            .stdin(std::process::Stdio::null())
            .stdout(log("kill.out"))
            .stderr(log("kill.err"))
            .spawn()
            .expect("spawn bash scripts/cdo-gate")
    };
    let pgid = child.id();
    let mut status = None;
    for _ in 0..1200 {
        status = child.try_wait().unwrap();
        if status.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let gone = top_watchers(&repo).is_empty() || {
        std::thread::sleep(std::time::Duration::from_secs(10));
        top_watchers(&repo).is_empty()
    };
    let left = top_watchers(&repo);
    // SAFETY: kill(2) on this test's own process group; no memory is touched.
    unsafe { libc::kill(-(pgid as i32), libc::SIGKILL) };
    let _ = child.wait();
    assert!(status.is_some(), "the gate did not end within 120 s");
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            status.unwrap().signal(),
            Some(libc::SIGKILL),
            "the gate's main shell was killed"
        );
    }
    assert!(
        fx.out().join("stub-fd9").exists(),
        "precondition: the gate's descendants inherit descriptor 9"
    );
    // The watcher ran, holding only stdin, stdout, stderr and its inotify
    // descriptor: none of the gate's (a slot lock would read as its holder).
    let seen = std::fs::read_to_string(fx.out().join("watchers")).unwrap_or_default();
    assert_eq!(seen, "0 1 2 3\n", "the watcher's descriptors");
    assert!(
        gone,
        "after a SIGKILL of the gate: a watcher was left behind: {left:?}"
    );
}

/// ⟨TLS-318⟩ T3 (E3), flag-only on a byte-clean tracked file, so only the guard
/// under test can refuse. Start: skip-worktree before the run, cleared during a
/// phase: no record. End: set during a phase; a `git` wrapper clears it at the
/// SECOND clean-status read (the end's), which the right order never reaches:
/// no record and no wrapper log. Control: an edited, assume-unchanged file
/// before the run: no record. Proofs: proofs.md "R2 start", "R2 end order".
#[cfg(unix)]
#[test]
fn presubmit_record_refuses_a_hidden_entry_at_either_end() {
    // A data file: the gate sources scripts/require-rttime, so the control's
    // edit must not land in a script.
    let rel = "tests/fixtures/a.al";
    let files = [(rel, "a\n")];
    // Start.
    let fx = Psub::new(&files);
    let repo = fx.repo();
    crate::git::run(&repo, &["update-index", "--skip-worktree", rel]);
    let v = String::from_utf8(crate::git::run(&repo, &["ls-files", "-v", rel]).stdout).unwrap();
    assert_eq!(v, format!("S {rel}\n"), "precondition: flagged");
    assert_eq!(fx.status(), "", "precondition: clean");
    let act = format!(
        "git -C '{}' update-index --no-skip-worktree {rel}",
        repo.display()
    );
    let text = fx.gate(&[("STUB_DO", &act)]);
    assert!(fx.out().join("done").exists(), "the stub ran: {text}");
    assert!(
        text.contains("no pre-submit record: the checkout at the run's start:"),
        "{text}"
    );
    assert_eq!(fx.record(), None, "start: {text}");

    // End.
    let fx = Psub::new(&files);
    let repo = fx.repo();
    fx.wrap(
        "git",
        "sh",
        &format!(
            "case \" $* \" in *' status --porcelain --untracked-files=normal '*)\n\
               n=$(cat \"$OUT/status-n\" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > \"$OUT/status-n\"\n\
               if [ $n = 2 ]; then \"$REAL\" -C '{0}' update-index --no-skip-worktree {rel} && echo cleared >> \"$OUT/wrap.log\"; fi ;;\n\
             esac\n\
             exec \"$REAL\" \"$@\"\n",
            repo.display()
        ),
    );
    let act = format!(
        "git -C '{}' update-index --skip-worktree {rel}",
        repo.display()
    );
    let text = fx.gate(&[("STUB_DO", &act)]);
    assert!(fx.out().join("done").exists(), "the stub ran: {text}");
    assert!(
        text.contains("no pre-submit record: the checkout at the run's end:"),
        "{text}"
    );
    assert!(
        !fx.out().join("wrap.log").exists(),
        "the end's clean-status read ran before the hidden-entry check: {text}"
    );
    assert_eq!(fx.record(), None, "end: {text}");

    // Control: an edited, hidden file.
    let fx = Psub::new(&files);
    let repo = fx.repo();
    std::fs::write(repo.join(rel), "edited\n").unwrap();
    crate::git::run(&repo, &["update-index", "--assume-unchanged", rel]);
    assert_eq!(fx.status(), "", "precondition: reads clean");
    let text = fx.gate(&[]);
    assert!(text.contains("assume-unchanged or skip-worktree"), "{text}");
    assert_eq!(fx.record(), None, "control: {text}");
}

/// ⟨TLS-318⟩ T4 (E4): a `git` wrapper edits and restores a tracked file with
/// `cp -p` at the FIRST clean-status read (the start's): the change check's
/// stamp is written before it, so it is caught. Proof: proofs.md "R3 order".
#[cfg(unix)]
#[test]
fn presubmit_record_stamps_before_the_start_read() {
    let fx = Psub::new(&[]);
    let f = fx.repo().join("scripts/require-rttime");
    fx.wrap(
        "git",
        "sh",
        &format!(
            "case \" $* \" in *' status --porcelain --untracked-files=normal '*)\n\
               if [ ! -e \"$OUT/edited\" ]; then\n\
                 cp -p '{0}' \"$OUT/f.bak\"; echo x >> '{0}'; cp -p \"$OUT/f.bak\" '{0}'; echo edited > \"$OUT/edited\"\n\
               fi ;;\n\
             esac\n\
             exec \"$REAL\" \"$@\"\n",
            f.display()
        ),
    );
    let text = fx.gate(&[]);
    assert!(fx.out().join("edited").exists(), "the wrapper ran: {text}");
    assert!(
        text.contains(
            "no pre-submit record: scripts/require-rttime changed during the run (ctime)"
        ),
        "{text}"
    );
    assert_eq!(fx.record(), None, "{text}");
}

/// ⟨TLS-318⟩ T5, the green control: writes during a phase under an ignored
/// `target/`, an ignored in-tree `CARGO_TARGET_DIR` (`target2/`, where the
/// stamp lives), straight into `.claude/` (not wholly ignored: its tracked
/// `commands/`), and an in-place rewrite of the ignored de-anonymization map:
/// the record is written. Review r1 (Fable I1), the cold twin: no map before
/// the run (a new worktree's first harness run creates it); cdo-gate makes
/// `{}` before its stamp, so the phase's write is in place and the record is
/// written. Proofs: proofs.md "R1 ignored pruned", "r1 deanon map".
#[cfg(unix)]
#[test]
fn presubmit_record_ignores_build_output_and_local_state() {
    for cold in [false, true] {
        presubmit_local_state_case(cold);
    }
}

#[cfg(unix)]
fn presubmit_local_state_case(cold: bool) {
    let fx = Psub::new(&[
        (
            ".gitignore",
            "/target/\n/target2/\n/.claude/*\n!/.claude/commands/\n/tests/goldens/semantic-edges/cdo-deanon-map.json\n",
        ),
        (".claude/commands/x.md", "x\n"),
        ("tests/goldens/semantic-edges/g.json", "{}\n"),
    ]);
    let repo = fx.repo();
    for d in ["target", "target2", ".claude"] {
        std::fs::create_dir_all(repo.join(d)).unwrap();
    }
    let map = repo.join("tests/goldens/semantic-edges/cdo-deanon-map.json");
    if !cold {
        std::fs::write(&map, "{}\n").unwrap();
    }
    assert_eq!(fx.status(), "", "precondition: clean");
    let act = format!(
        "echo y > '{0}/target/new'; echo y > '{0}/target2/new'; echo y > '{0}/.claude/new'; echo '{{\"a\":1}}' > '{1}'",
        repo.display(),
        map.display()
    );
    let target2 = repo.join("target2");
    let text = fx.gate(&[
        ("STUB_DO", &act),
        ("CARGO_TARGET_DIR", target2.to_str().unwrap()),
    ]);
    assert!(repo.join(".claude/new").exists(), "the stub ran: {text}");
    assert_eq!(
        std::fs::read_to_string(&map).unwrap(),
        "{\"a\":1}\n",
        "(cold {cold}) the phase wrote the map"
    );
    assert!(
        text.contains("pre-submit record for tree"),
        "(cold {cold}) {text}"
    );
    assert_eq!(
        fx.record().as_deref(),
        Some("l4_summary_differential\nprogram_resolve_harness\n"),
        "(cold {cold}) {text}"
    );
}

/// ⟨TLS-318⟩ T6: the start's probe fails, (a) `find` never reports it newer,
/// (b) `find` prints it (always, even in the stamp's own tick) but exits 1:
/// the run passes and records nothing. Case (a) runs all 2,000 probe rounds
/// (cdo-gate has no knob for the count, and a test hook would be a new seam).
/// Proofs: proofs.md "R3 probe" (a), "R3 exit codes" (b).
#[cfg(unix)]
#[test]
fn presubmit_record_needs_a_successful_probe() {
    for (case, act) in [("a", "exit 0"), ("b", "echo \"$1\"; exit 1")] {
        let fx = Psub::new(&[]);
        fx.wrap(
            "find",
            "sh",
            &format!(
                "case \"$*\" in *'/psub/probe -cnewer'*) {act} ;; esac\nexec \"$REAL\" \"$@\"\n"
            ),
        );
        let text = fx.gate(&[]);
        assert!(
            text.contains("no pre-submit record: the clock check at the run's start failed"),
            "({case}) {text}"
        );
        assert_eq!(fx.record(), None, "({case}) {text}");
    }
}

/// ⟨TLS-318⟩ Review r1 (sol, Fable M1): the walk's `find` runs succeed, then a
/// wrapper removes the walk file (its stdout), so psub_walk cannot read it and
/// fails with no output: no record. Proof: proofs.md "r1 walk status".
#[cfg(target_os = "linux")]
#[test]
fn presubmit_record_refuses_an_unreadable_walk() {
    let fx = Psub::new(&[]);
    fx.wrap(
        "find",
        "sh",
        "case \"$*\" in *'-type d'*'-printf N %D %p'*)\n\
           \"$REAL\" \"$@\"; rc=$?; w=$(readlink /proc/$$/fd/1); rm -f \"$w\" && echo \"$w\" > \"$OUT/removed\"; exit $rc ;;\n\
         esac\n\
         exec \"$REAL\" \"$@\"\n",
    );
    let text = fx.gate(&[]);
    let removed = std::fs::read_to_string(fx.out().join("removed")).unwrap_or_default();
    assert!(
        removed.trim_end().ends_with("/psub/walk"),
        "the wrapper removed the walk file: {removed:?} {text}"
    );
    assert!(
        text.contains("no pre-submit record: the ctime walk failed"),
        "{text}"
    );
    assert_eq!(fx.record(), None, "{text}");
}

/// ⟨TLS-318⟩ T6b: a `find` wrapper reports another device for one tracked
/// file in the walk: no record, "another filesystem". Proof: proofs.md "R3
/// device".
#[cfg(unix)]
#[test]
fn presubmit_record_refuses_another_filesystem() {
    use std::os::unix::fs::MetadataExt;
    let fx = Psub::new(&[]);
    // A device number the checkout is not on.
    let other = std::fs::metadata(fx.repo()).unwrap().dev() + 1;
    fx.wrap(
        "find",
        "bash",
        &format!(
            "set -o pipefail\n\
             case \"$*\" in *'-printf N %D %p'*)\n\
               \"$REAL\" \"$@\" | sed -z 's#^\\([NO]\\) [0-9]* \\(scripts/require-rttime\\)$#\\1 {other} \\2#'; exit ;;\n\
             esac\n\
             exec \"$REAL\" \"$@\"\n"
        ),
    );
    let text = fx.gate(&[]);
    assert!(
        text.contains(
            "no pre-submit record: scripts/require-rttime is on another filesystem than the run's stamp"
        ),
        "{text}"
    );
    assert_eq!(fx.record(), None, "{text}");
}

/// ⟨TLS-87⟩ A passing `--only` run records its phases under the tree it ran on,
/// in the shared git directory (`<common dir>/cdo-presubmit/<tree>`), so
/// `scripts/land` can check a branch had its pre-submit subset. The gate runs
/// from a throwaway git repository holding a copy of the scripts it needs, with
/// a stub `cargo` that passes every phase (or fails, or commits during the run):
/// it records nothing on a work tree with an untracked file (it would not name
/// exactly HEAD's tree), nothing for a FAILING run, nothing when run from
/// another checkout (cargo builds the current folder, not the script's), and
/// nothing when a commit lands during the run; clean, it records `harness,l4`;
/// a second run (`lsp`) on the same tree adds to the record.
///
/// Mutations (2026-11-18): the `record_presubmit` call dropped -> no record
/// (red); the clean-tree check dropped from `record_presubmit` -> the dirty run
/// records (red). Review r1 (Fable): the `rc == 0` condition dropped -> the
/// failing run records (red); the checkout check dropped from
/// `presubmit_clean_tree` -> the run from another checkout records (red); the
/// same-tree comparison dropped -> the run with a commit during it records its
/// starting tree (red). Each restored, green. Review r1 (sol): the
/// `presubmit_touched` check dropped -> the run whose test phase changed and
/// restored a tracked file records (red).
#[cfg(unix)]
#[test]
fn cdo_gate_only_pass_records_the_tree_it_ran_on() {
    use std::os::unix::fs::PermissionsExt;
    let repo = tempfile::tempdir().unwrap();
    let stub = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let scripts = repo.path().join("scripts");
    copy_gate_scripts(repo.path());
    crate::git::run(repo.path(), &["init", "-q", "-b", "master"]);
    crate::git::run(repo.path(), &["add", "scripts"]);
    crate::git::run(repo.path(), &["commit", "-q", "-m", "scripts"]);
    let tree =
        String::from_utf8(crate::git::run(repo.path(), &["rev-parse", "HEAD^{tree}"]).stdout)
            .unwrap()
            .trim()
            .to_string();
    // STUB_FAIL: every test phase fails. STUB_COMMIT=<repo>: the first test
    // phase commits a new file there (a commit landing during the run).
    // STUB_SUSPEND=<n> (TLS-104): a test phase sets the host's suspended-seconds
    // reading (CDO_HOST_SUSPENDED_FILE) to n: the host "slept" during it.
    // STUB_SLEEP_LINE (TLS-190): a test phase appends a suspend line of the
    // current second to the host's suspend log (CDO_SLEEP_LOG): kraken's format.
    // STUB_BUILD_FAIL (TLS-190 r1): the build (`--no-run`) fails, after that
    // line when STUB_SLEEP_LINE is set too.
    std::fs::write(
        stub.path().join("cargo"),
        "#!/bin/sh\n\
         sleep_line() { t=$(date -u +%Y-%m-%dT%H:%M:%SZ)\n\
           printf '{\"suspended\":\"%s\",\"resumed\":\"%s\",\"seconds\":0,\"kind\":\"suspend\"}\\n' \"$t\" \"$t\" >> \"$CDO_SLEEP_LOG\"; }\n\
         case \" $* \" in *' --no-run '*)\n\
           if [ -n \"$STUB_BUILD_FAIL\" ]; then [ -z \"$STUB_SLEEP_LINE\" ] || sleep_line; echo 'error: could not compile'; exit 101; fi ;; *)\n\
           if [ -n \"$STUB_SUSPEND\" ]; then echo \"$STUB_SUSPEND\" > \"$CDO_HOST_SUSPENDED_FILE\"; fi\n\
           if [ -n \"$STUB_SLEEP_LINE\" ]; then sleep_line; fi\n\
           if [ -n \"$KILL_HOLDER\" ]; then bash \"$KILL_HOLDER\" \"$CARGO_TARGET_DIR\"; fi\n\
           if [ -n \"$STUB_FAIL\" ]; then\n\
             echo 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 101\n\
           fi\n\
           if [ -n \"$STUB_TOUCH\" ]; then\n\
             cp \"$STUB_TOUCH\" \"$STUB_TOUCH.bak\"; echo x >> \"$STUB_TOUCH\"\n\
             cp \"$STUB_TOUCH.bak\" \"$STUB_TOUCH\"; rm \"$STUB_TOUCH.bak\"\n\
           fi\n\
           if [ -n \"$STUB_COMMIT\" ] && [ ! -e \"$STUB_COMMIT/late.txt\" ]; then\n\
             echo x > \"$STUB_COMMIT/late.txt\"\n\
             git -C \"$STUB_COMMIT\" add late.txt\n\
             git -C \"$STUB_COMMIT\" -c user.name=t -c user.email=t@t commit -qm late\n\
           fi\n\
           if [ -n \"$ALSEM_IR_CACHE_REPORT\" ]; then\n\
             echo '{\"event\":\"start\",\"pid\":7}' >> \"$ALSEM_IR_CACHE_REPORT\"\n\
             echo '{\"event\":\"end\",\"pid\":7,\"counters\":{\"eligible_files\":3,\"published_packages\":1}}' >> \"$ALSEM_IR_CACHE_REPORT\"\n\
           fi ;;\n\
         esac\n\
         echo 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'\n",
    )
    .unwrap();
    std::fs::set_permissions(
        stub.path().join("cargo"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        stub.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let other = tempfile::tempdir().unwrap();
    crate::git::run(other.path(), &["init", "-q", "-b", "master"]);
    // <subset>, the folder it runs from, extra environment, the exit it must give.
    let gate = |only: &str, cwd: &std::path::Path, env: &[(&str, &str)], rc: i32| {
        let mut cmd = crate::clean_env::command("bash");
        // TLS-190: never the host's real suspend log (none here: the clock decides).
        cmd.env("CDO_SLEEP_LOG", target.path().join("sleep.jsonl"));
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = crate::cdo_slot::owned(&mut cmd)
            .current_dir(cwd)
            .arg(scripts.join("cdo-gate"))
            .args(["--only", only])
            .arg(ws.path())
            .env("PATH", &path)
            // Stub tools: a HOME of its own (TLS-115).
            .env("HOME", stub.path())
            .env("CARGO_TARGET_DIR", target.path())
            .env("CDO_SLOT_DIR", target.path().join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .output()
            .expect("spawn bash scripts/cdo-gate");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(rc), "{text}");
        text
    };
    let here = repo.path();
    let records = repo.path().join(".git/cdo-presubmit");
    let record = records.join(&tree);

    // ⟨TLS-308 fix check⟩ The build folders' holder dies during the one phase: the
    // gate stops (exit 2) before any record. Proof (proofs.md F1): the heal_lease
    // before summarize removed -> a record is written (red).
    let text = gate("l4", here, &[("KILL_HOLDER", crate::KILL_HOLDER)], 2);
    assert!(text.contains("the folders were not held"), "{text}");
    assert!(!record.exists(), "a run with no holder recorded a pass");

    // Not clean (an untracked file): no record.
    std::fs::write(repo.path().join("scratch.txt"), "x").unwrap();
    let text = gate("harness,l4", here, &[], 0);
    assert!(text.contains("no pre-submit record"), "{text}");
    assert!(!record.exists(), "a dirty run recorded a pass");
    std::fs::remove_file(repo.path().join("scratch.txt")).unwrap();

    // A failing run: no record.
    gate("harness,l4", here, &[("STUB_FAIL", "1")], 1);
    assert!(!record.exists(), "a failing run recorded a pass");

    // Run from another checkout (cargo would build that one): no record.
    let text = gate("harness,l4", other.path(), &[], 0);
    assert!(text.contains("no pre-submit record"), "{text}");
    assert!(
        !record.exists(),
        "a run from another checkout recorded this tree"
    );

    // Review r1 (sol): a tracked file changed during the run and restored
    // before its end (clean at both ends): no record.
    let touched = scripts.join("require-rttime");
    let touch = [("STUB_TOUCH", touched.to_str().unwrap())];
    let text = gate("harness,l4", here, &touch, 0);
    assert!(text.contains("modified during the run"), "{text}");
    assert!(!record.exists(), "a run on changed code recorded the tree");

    // Clean, from its own checkout: recorded.
    let text = gate("harness,l4", here, &[], 0);
    assert!(text.contains("pre-submit record for tree"), "{text}");
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        "l4_summary_differential\nprogram_resolve_harness\n"
    );

    // Another subset on the same tree adds its phases.
    gate("lsp", here, &[], 0);
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        "l4_summary_differential\nlsp\nprogram_resolve_harness\n"
    );

    // A commit lands during the run: neither tree gets this run's phase.
    let commit = [("STUB_COMMIT", repo.path().to_str().unwrap())];
    let text = gate("output", here, &commit, 0);
    assert!(text.contains("no pre-submit record"), "{text}");
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        "l4_summary_differential\nlsp\nprogram_resolve_harness\n",
        "the starting tree got a phase it was not tested on to the end"
    );
    assert_eq!(
        std::fs::read_dir(&records).unwrap().count(),
        1,
        "the new tree got a record"
    );

    // ⟨TLS-104⟩ The host suspends 30 s during the first test phase (the stub
    // sets the reading from 100 to 130): that phase's line and the summary say
    // so; the next phase (reading unchanged) says nothing. The control: no
    // suspend, no note. Mutation (2026-11-20): `suspend_note` always returning
    // early -> no note (red); restored, green.
    let reading = target.path().join("suspended");
    let reading_s = reading.to_str().unwrap().to_string();
    std::fs::write(&reading, "100").unwrap();
    let env = [
        ("CDO_HOST_SUSPENDED_FILE", reading_s.as_str()),
        ("STUB_SUSPEND", "130"),
    ];
    let text = gate("harness,l4", other.path(), &env, 0);
    let noted: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("the host was suspended 30 s during this phase"))
        .collect();
    assert_eq!(noted.len(), 1, "one phase saw the suspend: {text}");
    assert!(
        noted[0].starts_with("cdo-gate: [program_resolve_harness]"),
        "{text}"
    );
    assert!(
        text.contains("cdo-gate:   host suspended 30 s during program_resolve_harness (its seconds include that time)"),
        "{text}"
    );
    std::fs::write(&reading, "100").unwrap();
    let text = gate(
        "harness,l4",
        other.path(),
        &[("CDO_HOST_SUSPENDED_FILE", reading_s.as_str())],
        0,
    );
    assert!(!text.contains("suspended"), "{text}");

    // ⟨TLS-190⟩ A failing phase with a suspend line inside its window (the
    // stub appends it to the fake log while the phase runs): VOID, the gate
    // exits 66 ending with `cdo-gate: VOID`, records no presubmit pass, and the
    // decision is stored (`<phase>.void`), so `--summary=` replays it; with the
    // file gone (a run from before TLS-190) the replay says FAILED as before.
    // The same failure with the log's only suspend months before: FAILED, 1.
    // Planned proofs: `phase_void` printing nothing -> the first run exits 1
    // (red); the summary ignoring `.void` -> the replay says FAILED (red);
    // `record_presubmit` on a 66 -> a second record appears (red).
    let sleep_log = target.path().join("sleep.jsonl");
    let sleep_log_s = sleep_log.to_str().unwrap().to_string();
    let _ = std::fs::remove_file(&sleep_log);
    let n_records = std::fs::read_dir(&records).unwrap().count();
    let text = gate(
        "harness,l4",
        here,
        &[
            ("STUB_FAIL", "1"),
            ("STUB_SLEEP_LINE", "1"),
            ("CDO_SLEEP_LOG", sleep_log_s.as_str()),
        ],
        66,
    );
    let row = |text: &str, phase: &str| {
        text.lines()
            .find(|l| l.starts_with(&format!("cdo-gate:   {phase} ")))
            .unwrap_or_else(|| panic!("a {phase} row: {text}"))
            .to_string()
    };
    assert!(
        row(&text, "program_resolve_harness").contains("VOID (101)"),
        "{text}"
    );
    assert!(text.lines().any(|l| l == "cdo-gate: VOID"), "{text}");
    assert!(!text.contains("cdo-gate: FAIL"), "{text}");
    assert_eq!(
        std::fs::read_dir(&records).unwrap().count(),
        n_records,
        "a VOID gate recorded a presubmit pass"
    );
    let void_run = std::fs::read_dir(target.path().join("cdo-gate-logs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join("program_resolve_harness.void").exists())
        .expect("the VOID decision is stored with the phase");
    let replay = |dir: &std::path::Path| {
        let out = crate::clean_env::command("bash")
            .arg(scripts.join("cdo-gate"))
            .arg(format!("--summary={}", dir.display()))
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (code, text) = replay(&void_run);
    assert_eq!(code, Some(66), "{text}");
    assert!(
        row(&text, "program_resolve_harness").contains("VOID (101)"),
        "{text}"
    );
    for p in ["program_resolve_harness", "l4_summary_differential"] {
        let _ = std::fs::remove_file(void_run.join(format!("{p}.void")));
    }
    let (code, text) = replay(&void_run);
    assert_eq!(code, Some(1), "an old run reads as before: {text}");
    assert!(
        row(&text, "program_resolve_harness").contains("FAILED (101)"),
        "{text}"
    );

    std::fs::write(
        &sleep_log,
        "{\"alive\":\"2026-01-01T00:00:00Z\"}\n\
         {\"suspended\":\"2026-01-01T00:01:00Z\",\"resumed\":\"2026-01-01T00:30:00Z\",\"seconds\":1740,\"kind\":\"suspend\"}\n",
    )
    .unwrap();
    let text = gate(
        "harness,l4",
        here,
        &[("STUB_FAIL", "1"), ("CDO_SLEEP_LOG", sleep_log_s.as_str())],
        1,
    );
    assert!(
        row(&text, "program_resolve_harness").contains("FAILED (101)") && !text.contains("VOID"),
        "{text}"
    );

    // ⟨TLS-190 r1, Fable⟩ The build phase: a failed build with a suspend line in
    // its window stops the gate with VOID (66) and the anchored line; the same
    // failed build with no suspend line is FAIL (1). Planned proof: the build's
    // `.void` check removed from the build stop -> exit 1 (red).
    let _ = std::fs::remove_file(&sleep_log);
    let text = gate(
        "harness,l4",
        here,
        &[
            ("STUB_BUILD_FAIL", "1"),
            ("STUB_SLEEP_LINE", "1"),
            ("CDO_SLEEP_LOG", sleep_log_s.as_str()),
        ],
        66,
    );
    assert!(
        text.contains("the build failed in a window a host suspend overlapped")
            && text.lines().any(|l| l == "cdo-gate: VOID")
            && !text.contains("cdo-gate: FAIL"),
        "{text}"
    );
    let _ = std::fs::remove_file(&sleep_log);
    let text = gate(
        "harness,l4",
        here,
        &[
            ("STUB_BUILD_FAIL", "1"),
            ("CDO_SLEEP_LOG", sleep_log_s.as_str()),
        ],
        1,
    );
    assert!(text.contains("cdo-gate: FAIL (the build"), "{text}");
    assert!(!text.contains("VOID"), "{text}");

    // ⟨TLS-190 r1, Fable⟩ A gate whose ONLY non-passing phase is a VOID speed
    // phase exits 66 with `cdo-gate: VOID` (the replay of a run folder written by
    // hand, as the gate stores it). Planned proof: `voided` counted as a failure
    // in `summarize` -> exit 1 (red).
    let only_void = tempfile::tempdir().unwrap();
    let lv = only_void.path();
    std::fs::write(lv.join("split-impact"), "").unwrap();
    std::fs::write(lv.join("speed.status"), "66 300\n").unwrap();
    std::fs::write(
        lv.join("speed.void"),
        "VOID: host suspended 9 s (clock: +9 s): nothing is judged; re-run\n",
    )
    .unwrap();
    std::fs::write(
        lv.join("speed.log"),
        "  300 cdo-speed: VOID: host suspended 9 s (clock: +9 s): nothing is judged; re-run\n",
    )
    .unwrap();
    for p in [
        "program_resolve_harness",
        "lsp",
        "l4_summary_differential",
        "lib_cdo",
        "output_cdo",
        "output_cdo_impact",
    ] {
        std::fs::write(lv.join(format!("{p}.status")), "0 10\n").unwrap();
        std::fs::write(
            lv.join(format!("{p}.log")),
            "    1 test result: ok. 3 passed; 0 failed; 0 ignored\n",
        )
        .unwrap();
    }
    let (code, text) = replay(lv);
    assert_eq!(code, Some(66), "{text}");
    assert!(row(&text, "speed").contains("VOID (66)"), "{text}");
    assert_eq!(text.lines().last(), Some("cdo-gate: VOID"), "{text}");

    // ⟨TLS-190⟩ The speed phase is VOID only on cdo-speed's own anchored line
    // with its exit 66 (a full gate, cdo-speed a stub; lib_cdo fails on the stub
    // cargo's listing, so the gate exits 1 either way: a real failure beats a
    // VOID). A 66 whose log has the words only inside another line: FAILED (66).
    // An untracked product file keeps the speed phase (a diff of scripts only
    // skips it). Planned proof: the anchor dropped from phase_void's grep -> the
    // foreign line reads VOID (red).
    std::fs::write(
        scripts.join("cdo-speed"),
        "#!/bin/sh\ncase \" $* \" in *' --build-only '*) eval \"${STUB_SPEED_BUILD:-}\"; exit 0 ;; esac\neval \"$STUB_SPEED\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/x.rs"), "").unwrap();
    let full_with = |speed: &str, build: &str| {
        let mut cmd = crate::clean_env::command("bash");
        // ⟨TLS-322⟩ On x86-64: the speed phase is refused elsewhere.
        let out = crate::on_host(cmd.env("PATH", &path), "x86_64")
            .current_dir(here)
            .arg(scripts.join("cdo-gate"))
            .arg(ws.path())
            .env("HOME", stub.path())
            .env("CARGO_TARGET_DIR", target.path())
            .env("CDO_SLOT_DIR", target.path().join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_SLEEP_LOG", target.path().join("no-sleep.jsonl"))
            .env("STUB_SPEED", speed)
            .env("STUB_SPEED_BUILD", build)
            .env_remove("TREE_SITTER_AL_PATH")
            .output()
            .expect("spawn bash scripts/cdo-gate");
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let full = |speed: &str| full_with(speed, "");
    let (code, text) = full(
        "echo 'cdo-speed: VOID: host suspended 5 s (clock: +5 s): nothing is judged; re-run'; exit 66",
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        row(&text, "speed").contains("VOID (66)")
            && row(&text, "speed").contains("VOID: host suspended 5 s"),
        "{text}"
    );
    let (code, text) = full("echo 'a test said: cdo-speed: VOID: host suspended 5 s'; exit 66");
    assert_eq!(code, Some(1), "{text}");
    assert!(row(&text, "speed").contains("FAILED (66)"), "{text}");

    // ⟨TLS-190 r1, Fable⟩ The speed BUILD failing in a suspend window: the speed
    // row is VOID (its build's decision goes along); the same failure with no
    // suspend line: FAILED (1). (lib_cdo still fails, so only the row is pinned.)
    // Planned proof: the `.void` copy removed -> the row reads FAILED (1) (red).
    let no_sleep = target.path().join("no-sleep.jsonl");
    let _ = std::fs::remove_file(&no_sleep);
    let (_, text) = full_with(
        "exit 0",
        "t=$(date -u +%Y-%m-%dT%H:%M:%SZ); \
         printf '{\"suspended\":\"%s\",\"resumed\":\"%s\",\"seconds\":0,\"kind\":\"suspend\"}\\n' \"$t\" \"$t\" >> \"$CDO_SLEEP_LOG\"; \
         echo 'error: could not compile'; exit 1",
    );
    let _ = std::fs::remove_file(&no_sleep);
    assert!(row(&text, "speed").contains("VOID (1)"), "{text}");
    let (_, text) = full_with("exit 0", "echo 'error: could not compile'; exit 1");
    assert!(row(&text, "speed").contains("FAILED (1)"), "{text}");

    // ⟨TLS-308⟩ A use pin: the speed build and the timed run get one token, this
    // run's own (16 hex digits), so the timed run takes only this run's head record.
    // Proofs (Edit, reverted; proofs.md): `speed_token=` removed, or the timed run's
    // `--run-token` dropped -> the speed row FAILED (red).
    let tok = target.path().join("speed-token");
    let record = format!(
        "while [ $# -gt 0 ]; do [ \"$1\" = --run-token ] && printf '%s' \"$2\" > '{t}'; shift; done",
        t = tok.display()
    );
    let check = format!(
        "t=$(cat '{t}'); printf '%s' \"$t\" | grep -Eqx '[0-9a-f]{{16}}' || {{ echo 'no token'; exit 1; }}; \
         case \" $* \" in *\" --run-token $t \"*) exit 0 ;; esac; echo 'another token'; exit 1",
        t = tok.display()
    );
    let (_, text) = full_with(&check, &record);
    assert!(
        !row(&text, "speed").contains("FAILED") && tok.exists(),
        "{text}"
    );

    // ⟨TLS-517⟩ Both cdo-speed runs are told the grammar folder that the gate checked.
    let g = repo.path().join("tree-sitter-al");
    std::fs::create_dir(&g).unwrap();
    let g = g.canonicalize().unwrap();
    let told = format!("[ \"$TREE_SITTER_AL_PATH\" = '{}' ] || exit 1", g.display());
    let (_, text) = full_with(&told, &told);
    let speed = row(&text, "speed");
    assert!(
        !speed.contains("FAILED") && !speed.contains("VOID"),
        "{text}"
    );
}

/// ⟨TLS-322⟩ Off x86-64 a gate whose speed phase would run stops before it takes the slot
/// or builds anything (no cargo call): ⟨TLS-323⟩ the phase runs there only on a machine with
/// an open entry (`laptop_gate_builds_in_turn_and_proves_its_speed_pass`).
/// `--no-speed`, or a diff with no product code, gets past that. cdo-speed (`--warm`
/// too) stops the same way; cdo-before-after runs there without seconds (TLS-327,
/// `before_after_compares_without_seconds_off_x86_64`). In a checkout of its own: the rule
/// reads the checkout's diff.
///
/// Proofs (with Edit, reverted): /work/.al-sem/tools-notes/tls322/proofs.md.
#[cfg(unix)]
#[test]
fn timed_scripts_stop_before_slot_and_build_off_x86_64() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    copy_gate_scripts(&repo);
    std::fs::create_dir(repo.join("tests")).unwrap();
    std::fs::write(repo.join("tests/x.rs"), "one\n").unwrap();
    crate::git::run(&repo, &["init", "-q", "-b", "master"]);
    crate::git::run(&repo, &["add", "-A"]);
    crate::git::run(&repo, &["commit", "-qm", "base"]);
    std::fs::write(repo.join("tests/x.rs"), "two\n").unwrap();
    let (cargo, calls) = (dir.path().join("cargo"), dir.path().join("calls"));
    let stub = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", calls.display());
    std::fs::write(&cargo, stub).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |program: &str, script: &str, args: &[&str]| {
        let mut cmd = crate::clean_env::command(program);
        private_slot(&mut cmd, dir.path())
            .arg(repo.join("scripts").join(script))
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("HOME", dir.path())
            .env("ALSEM_SPEED_CACHE", dir.path().join("cache"))
            .env("CARGO_TARGET_DIR", dir.path().join("target"))
            .env("CDO_PRESUBMIT_DIR", dir.path().join("presubmit"))
            .env("CDO_PASS_DIR", dir.path().join("pass"));
        let out = crate::on_host(&mut cmd, "aarch64").output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let ws = repo.to_str().unwrap();
    let no_phase = "cdo-gate: FAIL: the speed phase can't run on this host (aarch64): KRAKEN_TARGET is not set, so this machine has no name; if this change";
    std::fs::create_dir(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/x.rs"), "fn x() {}\n").unwrap();
    let no_timing = "no timed run on this host (aarch64): KRAKEN_TARGET is not set";
    for (program, script, args, exit, why) in [
        ("bash", "cdo-gate", &[ws][..], 1, no_phase),
        ("python3", "cdo-speed", &[ws], 2, no_timing),
        ("python3", "cdo-speed", &[ws, "--build-only"], 2, no_timing),
        ("python3", "cdo-speed", &["--warm", "HEAD"], 2, no_timing),
    ] {
        let (code, text) = run(program, script, args);
        assert_eq!(code, Some(exit), "{script} {args:?}: {text}");
        assert!(text.contains(why), "{script} {args:?}: {text}");
        assert!(!calls.exists(), "{script} {args:?} built: {text}");
        assert!(
            !dir.path().join("slot").exists(),
            "{script} {args:?} went to the slot: {text}"
        );
    }
    let reaches_its_build = |args: &[&str]| {
        let (code, text) = run("bash", "cdo-gate", args);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(!text.contains(no_phase), "{args:?}: {text}");
        std::fs::remove_file(&calls).unwrap_or_else(|_| panic!("{args:?} never built: {text}"));
    };
    reaches_its_build(&["--no-speed", ws]);
    // Only tests/ changed: no speed phase.
    std::fs::remove_dir_all(repo.join("src")).unwrap();
    reaches_its_build(&[ws]);
}

/// TLS-58 review r1: a real `--only harness,l4,lsp,output` run, with a stub
/// `cargo` that logs each call. It builds just those targets, runs just those
/// phases, each with the full gate's command and `ENFORCE_CDO_WS=1` and with
/// the memory sampler running (where the container's cgroup is readable),
/// never the speed check or the impact ratchets, writes `only` (not
/// `split-impact`), and its verdict is SUBSET. (`lib`'s run needs a libtest
/// listing a stub cannot fake; its build selector is pinned by the dry run.)
///
/// Mutations: drop `speed=0` from the `--only` branch -> the speed phase runs
/// and the run is no longer the subset it claims; start `memory_sampler` only
/// outside a subset -> `SAMPLED=no`; TLS-74: `gate_tree_rss` without its
/// `engines=N` field, or counting nothing (`engines=0` written as is) -> no
/// sample line matches -> `SAMPLED=no`; TLS-524: no `heal_done` after the build -> the test
/// runs are NOTED; `phase_fresh` without its record -> the phases' builds are not.
#[cfg(unix)]
#[test]
fn cdo_gate_only_run_builds_and_runs_just_its_phases() {
    use std::os::unix::fs::PermissionsExt;
    let stub = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let calls = stub.path().join("calls");
    // The sampler starts before the build and takes a sample every 2 s;
    // each phase call waits (up to 10 s) to see it. TLS-74: the phase
    // call runs a stand-in `alsem` (bash under that name; `; :` keeps bash from
    // replacing itself with `sleep`) meanwhile, so the
    // sample it waits for must count one (`engines=` 1 or more).
    let sampler = std::fs::read_to_string("/sys/fs/cgroup/memory.stat").is_ok();
    std::os::unix::fs::symlink("/bin/bash", stub.path().join("alsem")).unwrap();
    std::fs::write(
        stub.path().join("cargo"),
        format!(
            "#!/bin/sh\ns=''\n\
             case \" $* \" in *' --no-run '*) ;; *)\n\
               s=' SAMPLED=no'\n\
               if [ '{sampler}' = true ]; then '{}' -c 'sleep 12; :' & a=$!; i=0; while [ $i -lt 100 ]; do\n\
                 if grep -qsE '^[0-9]+ [0-9]+ [0-9]+ engines=[1-9][0-9]*' \"$CARGO_TARGET_DIR\"/cdo-gate-logs/*/memory.timeline; then s=' SAMPLED=yes'; break; fi\n\
                 sleep 0.1; i=$((i + 1)); done; kill $a 2>/dev/null; else s=''; fi ;;\n\
             esac\n\
             n=''; [ -z \"$(ls \"$CARGO_TARGET_DIR/cdo/.heal-inflight\" 2>/dev/null)\" ] || n=' NOTED'\n\
             echo \"ENFORCE=$ENFORCE_CDO_WS$s$n IR=$ALSEM_IR_CACHE $*\" >> '{}'\n\
             if [ -n \"$ALSEM_IR_CACHE_REPORT\" ]; then\n\
               echo '{{\"event\":\"start\",\"pid\":7}}' >> \"$ALSEM_IR_CACHE_REPORT\"\n\
               echo '{{\"event\":\"end\",\"pid\":7,\"counters\":{{\"eligible_files\":3,\"published_packages\":1}}}}' >> \"$ALSEM_IR_CACHE_REPORT\"\n\
             fi\n\
             CLAUDE_CODE_SESSION_ID=other CDO_SLOT_TOKEN= bash '{}' status >> '{}' 2>&1\n\
             echo 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'\n",
            stub.path().join("alsem").display(),
            calls.display(),
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot"),
            stub.path().join("slot-seen").display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        stub.path().join("cargo"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        stub.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // ⟨TLS-512⟩ In a checkout that names no grammar: the gate runs only with the one its checkout names.
    let checkout = Psub::new(&[]);
    let out = crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .arg(checkout.repo().join("scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .args(["--only", "harness,l4,lsp,output"])
        .arg(ws.path())
        .env("PATH", path)
        .env("HOME", stub.path())
        .env("CARGO_TARGET_DIR", target.path())
        // A slot of its own (TLS-60): never the tentacle's real one.
        .env("CDO_SLOT_DIR", target.path().join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        // TLS-87: a stubbed pass must never record a pre-submit pass for the
        // real tree (it would on a clean checkout).
        .env("CDO_PRESUBMIT_DIR", target.path().join("presubmit"))
        // TLS-232: nor a pass record (its ALSEM_IR_CACHE below already makes
        // the run write none; this keeps the real folder out of reach anyway).
        .env("CDO_PASS_DIR", target.path().join("pass"))
        // The `.cargo/config.toml` `[env]` default a real cargo gives each test;
        // the stub cargo does not apply it (TLS-115: no longer inherited).
        .env("ALSEM_IR_CACHE", "off")
        .output()
        .expect("spawn bash scripts/cdo-gate");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("cdo-gate: PASS (SUBSET --only harness,l4,lsp,output: not a landing gate"),
        "{text}"
    );
    let calls = std::fs::read_to_string(&calls).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    let s = if sampler { " SAMPLED=yes" } else { "" };
    let build =
        |targets: &str| format!("ENFORCE=1 NOTED IR=off test --profile cdo --no-run {targets}");
    assert_eq!(
        lines,
        [
            // ENG-110: the IR cache on for output_cdo only; the others keep the
            // test's own (cargo `[env]`) off.
            // ⟨TLS-524⟩ NOTED: cargo ran under an in-flight record, so a kill there resets the
            // folder. Every call that may build has one, no test run does.
            build(
                "--test program_resolve_harness --test l4_summary_differential --test lsp --test cli"
            ),
            build("--test program_resolve_harness"),
            format!(
                "ENFORCE=1{s} IR=off test --profile cdo --test program_resolve_harness -- --test-threads=4"
            ),
            build("--test l4_summary_differential"),
            format!("ENFORCE=1{s} IR=off test --profile cdo --test l4_summary_differential"),
            build("--test lsp"),
            format!(
                "ENFORCE=1{s} IR=off test --profile cdo --test lsp -- program_graph:: snapshot_robustness::"
            ),
            build("--test cli"),
            format!(
                "ENFORCE=1{s} IR=on test --profile cdo --test cli output_cdo:: -- --skip output_cdo::cdo_impact"
            ),
        ],
        "{text}"
    );
    // ENG-110: the output phase's report was judged (the stub wrote a start and an end
    // line) and the summary says so.
    assert!(
        text.contains("cdo-gate:   IR cache output_cdo: IR: PASS output"),
        "{text}"
    );
    let runs: Vec<_> = std::fs::read_dir(target.path().join("cdo-gate-logs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].join("only").is_file());
    assert!(!runs[0].join("split-impact").exists());
    assert!(!runs[0].join("speed.status").exists());
    // A tree with no product change takes the TLS-20 speed skip instead, which
    // would hide a subset that tried the speed check (Fable r2).
    assert!(!runs[0].join("speed-skipped").exists());
    // TLS-60: the gate held the CDO slot through every cargo call, as another
    // session saw it (mutation: cdo-gate without its acquire -> `free`).
    let seen = std::fs::read_to_string(stub.path().join("slot-seen")).unwrap();
    assert_eq!(seen.lines().count(), 9, "{seen}");
    for line in seen.lines() {
        assert!(
            line.starts_with("held by cdo-gate (cdo-gate --only harness,l4,lsp,output) since "),
            "{seen}"
        );
    }
}

/// TLS-18: `cdo-speed --warm REV` (what `merge-and-push` runs after a landing)
/// fills exactly the cache entry a gate reads for its base: with that entry
/// present (a speed cache in a temporary folder, `ALSEM_SPEED_CACHE`, holding
/// a placeholder binary at `bin/<HEAD's sha>-g<grammar commit>-r<compilers>/alsem`,
/// TLS-198's key, in ⟨TLS-357⟩ a throwaway checkout with its own grammar clone (never the
/// host's) and stub compilers), it finds it and builds nothing. A `cargo` that always fails (but
/// answers `-V`) is first on `PATH`, so a warm that looked anywhere else would try
/// to build and fail.
///
/// Mutation: `--warm` keyed by anything but the commit's sha (as
/// `cached_binary` keys it) -> it builds, the stub `cargo` fails, exit 2.
#[cfg(target_os = "linux")]
#[test]
fn speed_warm_reads_the_gates_own_cache_entry() {
    // ⟨TLS-357⟩ The throwaway checkout and its own grammar clone: never the host's.
    let t = Throwaway::new();
    let head = t.git("repo", &["rev-parse", "HEAD"]);
    let cache = t.path("cache");
    // Stub compilers (the key's `-r` part): fixed outputs, never the host's.
    let (rustc_v, cc_v) = ("rustc 1.96.0 (stub)\n", "cc (stub) 14\n");
    let r = toolchain_digest(&[
        format!("{rustc_v}{TOOLCHAIN_FILE}").as_bytes(),
        CARGO_V_OUT.as_bytes(),
        cc_v.as_bytes(),
    ]);
    let g = t.named_grammar("HEAD");
    let bin = cache.join("bin").join(format!("{head}-g{}{r}", &g[..12]));
    assert_eq!(bin, t.bin(&cache), "the key restated");
    std::fs::create_dir_all(&bin).unwrap();
    write_elf(&bin.join("alsem"), "placeholder");
    // ⟨TLS-308⟩ An entry is used only with the digest it was published with.
    keep_digest(&bin.join("alsem"));
    // The failing cargo (it answers `-V` only).
    let (code, text) = t.speed(&["--warm", &head], &cache, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("cached binary"), "{text}");
    assert!(
        text.contains(&format!("warm: {head} = {}", &head[..10])),
        "{text}"
    );
}

/// ⟨TLS-267, Fable r1 P2-1⟩ `cdo-speed --warm` (started detached by
/// merge-and-push, maybe after `land --gh-ci` let the slot go) is a build
/// entry: while another owner's CDO timing runs, its cargo does not start; it
/// starts once the timing ends. A stub `cargo` logs every build (and fails it:
/// nothing is cached here, so the warm builds).
///
/// Proof (2026-12-08, with Edit): `warm_entry` skipped (`if False and ...`)
/// -> red (cargo started under the timing); restored -> passed. The refusal's
/// `return False` as `return True` -> red (the refused warm built); restored
/// -> passed.
#[cfg(target_os = "linux")]
#[test]
fn speed_warm_waits_for_a_timing_before_its_build() {
    // ⟨TLS-357⟩ The throwaway checkout and its own grammar clone: never the host's.
    let t = Throwaway::new();
    let head = t.git("repo", &["rev-parse", "HEAD"]);
    let cache = t.path("cache");
    // Its failing cargo, which also logs each build.
    let builds = t.path("builds");
    std::fs::write(
        t.path("bin-fail/cargo"),
        format!(
            "#!/bin/sh\n{CARGO_V}[ \"$1\" = metadata ] && exit 0\necho \"$*\" >> '{}'\nexit 1\n",
            builds.display()
        ),
    )
    .unwrap();
    let slot_dir = t.path("slot");
    let slot = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");
    let slot_env = [
        ("CDO_SLOT_DIR", slot_dir.to_str().unwrap()),
        ("CDO_SLOT_MEM_MIN_GB", "0"),
        ("CDO_SLOT_POLL_S", "1"),
        ("CDO_SLOT_TIMED_GRACE_S", "0"),
        ("CDO_SLOT_BUILD_NAMES", "tls89-none"),
        ("CDO_SLOT_BUILD_SCRIPTS", "tls89-none"),
    ];
    // Another owner's timing, bound to a sleeper.
    let mut timer = crate::cdo_slot::owned(&mut std::process::Command::new("sleep"))
        .arg("600")
        .spawn()
        .unwrap();
    let tpid = timer.id().to_string();
    let take = crate::on_host(&mut crate::clean_env::command("bash"), "x86_64")
        .args([
            slot, "acquire", "lane", "a timing", "--bind", &tpid, "--timed",
        ])
        .envs(slot_env)
        .env("CLAUDE_CODE_SESSION_ID", "timer")
        .output()
        .unwrap();
    assert!(take.status.success(), "{take:?}");
    // Fable r2 N3: a check that refuses (here `enter --wait` past its 1 s
    // deadline, exit 6) is no admission: nothing is built.
    let mut once = slot_env.to_vec();
    once.push(("CDO_SLOT_ENTRY_WAIT_S", "1"));
    let refused = t
        .speed_cmd(&["--warm", &head], &cache, false, &once)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(refused.status.code(), Some(1), "{text}");
    assert!(
        text.contains(
            "warm: not built: the CDO timing check refused it (scripts/cdo-slot enter, exit 6)"
        ),
        "{text}"
    );
    assert!(!builds.exists(), "a refused warm built: {text}");
    let out_path = t.path("out");
    let out = std::fs::File::create(&out_path).unwrap();
    let mut warm = t
        .speed_cmd(&["--warm", &head], &cache, false, &slot_env)
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let t0 = std::time::Instant::now();
    while !std::fs::read_to_string(&out_path)
        .unwrap_or_default()
        .contains("waiting for the CDO timing to end")
    {
        assert!(
            !builds.exists(),
            "cargo started under the timing: {}",
            std::fs::read_to_string(&out_path).unwrap_or_default()
        );
        assert!(
            t0.elapsed().as_secs() < 60,
            "the warm never waited: {}",
            std::fs::read_to_string(&out_path).unwrap_or_default()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(
        !builds.exists(),
        "cargo started under the timing: {}",
        std::fs::read_to_string(&builds).unwrap_or_default()
    );
    let _ = timer.kill();
    let _ = timer.wait();
    let status = warm.wait().unwrap();
    let text = std::fs::read_to_string(&out_path).unwrap();
    assert_ne!(status.code(), Some(0), "the stub build fails: {text}");
    let b = std::fs::read_to_string(&builds).unwrap_or_default();
    assert!(
        b.contains("build --profile release-fast"),
        "the build after the timing: {b}\n{text}"
    );
}

/// ⟨TLS-308⟩ A stub cargo's shell lines that "build" `alsem` in
/// `$CARGO_TARGET_DIR/release-fast`: an ELF stub (cdo-speed keeps only ELF files)
/// whose script is `built` ([`built`] gives its bytes).
#[cfg(target_os = "linux")]
fn build_built() -> String {
    format!(
        "{}mkdir -p \"$CARGO_TARGET_DIR/release-fast\" && printf built | elf_stub_to \"$CARGO_TARGET_DIR/release-fast/alsem\"\n",
        crate::elf_stub::shell_fn()
    )
}

/// The bytes [`build_built`] writes.
#[cfg(target_os = "linux")]
fn built() -> Vec<u8> {
    crate::elf_stub::stub("built")
}

/// TLS-33: the speed check builds the working tree in ci-steps' optimized
/// build folder (`<target>/gate-release`), where `ci-steps all` already built
/// the same tree, not in the main target folder (where it rebuilt al-sem). A
/// stub `cargo` first on `PATH` records the `CARGO_TARGET_DIR` it is given and
/// leaves a binary there; the base is a given binary, so nothing else builds.
///
/// Mutation (2026-11-13): `build_working_tree` without its `CARGO_TARGET_DIR`
/// -> the stub builds in the main target folder, `cdo-speed` finds no binary
/// in `gate-release` and exits 2 (the exit-code assert fails).
#[cfg(target_os = "linux")]
#[test]
fn speed_build_uses_the_gate_release_folder() {
    // ⟨TLS-357⟩ A throwaway checkout with its own grammar clone: never the host's.
    let t = Throwaway::new();
    let record = t.path("target-dir");
    std::fs::write(
        t.path("bin-ok/cargo"),
        format!(
            // TLS-198: `-V` (the keep key's compilers) records nothing.
            "#!/bin/sh\n{CARGO_V}[ \"$1\" = metadata ] && exit 0\nprintf '%s' \"$CARGO_TARGET_DIR\" > '{}'\n{}",
            record.display(),
            build_built()
        ),
    )
    .unwrap();
    // ⟨TLS-308⟩ A use pin: an empty rlib planted in gate-release's profile is gone
    // (target_heal reset the folder before the build).
    let planted = t.path("target/gate-release/release-fast/deps/libz-1.rlib");
    std::fs::create_dir_all(planted.parent().unwrap()).unwrap();
    std::fs::write(&planted, b"").unwrap();
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let (code, text) = t.speed(
        &[
            ws.to_str().unwrap(),
            "--build-only",
            "--base-exe",
            base.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
        &t.path("cache"),
        true,
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        std::fs::read_to_string(&record).expect("the stub cargo ran"),
        t.path("target/gate-release").display().to_string(),
        "the working tree is built in ci-steps' folder: {text}"
    );
    assert!(!planted.exists(), "built on an empty output: {text}");
}

/// ⟨TLS-308 r2, sol⟩ The working tree's fresh build keeps only an ELF file, as the
/// archive path does: a non-empty executable script left as `alsem` is never
/// copied or timed (exit 2).
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_build_keeps_only_an_elf_working_tree_binary() {
    // ⟨TLS-357⟩ A throwaway checkout with its own grammar clone: never the host's (the
    // gate container's is no git folder, so the run stopped before the ELF check).
    let t = Throwaway::new();
    std::fs::write(
        t.path("bin-ok/cargo"),
        format!(
            "#!/bin/sh\n{CARGO_V}[ \"$1\" = metadata ] && exit 0\nmkdir -p \"$CARGO_TARGET_DIR/release-fast\" && printf '#!/bin/sh\\nexit 0\\n' > \"$CARGO_TARGET_DIR/release-fast/alsem\" && chmod +x \"$CARGO_TARGET_DIR/release-fast/alsem\"\n"
        ),
    )
    .unwrap();
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let (code, text) = t.speed(
        &[
            ws.to_str().unwrap(),
            "--build-only",
            "--base-exe",
            base.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
        &t.path("cache"),
        true,
        &[],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("is not an ELF file"), "{text}");
}

/// TLS-77: `scripts/profile` builds the `profiling` profile and records it with
/// samply, and a profile of a failed command is not reported as a result.
/// - `--dry-run`: the exact build and record commands, arguments quoted;
/// - usage errors (another binary, `-o` with no file) exit 2;
/// - a real run against stub `cargo` (it builds a fake binary that exits
///   `STUB_RC`) and `samply` (it runs what follows `--`, as samply does, and exits
///   0 whatever it did): exit 0 and "wrote" for a clean command; the command's own
///   exit code and a warning for a failed one (review TLS-77, Fable: samply's 0
///   made a usage error look like a profile);
/// - the profile in Cargo.toml keeps what samply reads: symbols and line tables.
///
/// Mutations (2026-11-15): the exit-code check after `samply record` removed ->
/// the failed command's run exits 0 and the test fails; the missing-status
/// check removed -> the never-run command reads as "wrote", exit 0.
#[cfg(unix)]
#[test]
fn profile_script_builds_symbols_and_passes_the_exit_code() {
    use std::os::unix::fs::PermissionsExt;
    let root = env!("CARGO_MANIFEST_DIR");
    let stub = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let log = stub.path().join("log");
    for (name, body) in [
        (
            "cargo",
            "printf 'cargo %s\\n' \"$*\" >> \"$STUB_LOG\"\n\
             mkdir -p \"$CARGO_TARGET_DIR/profiling\"\n\
             printf '#!/usr/bin/env bash\\nexit \"$STUB_RC\"\\n' > \"$CARGO_TARGET_DIR/profiling/alsem\"\n\
             chmod +x \"$CARGO_TARGET_DIR/profiling/alsem\"",
        ),
        (
            "samply",
            "printf 'samply %s\\n' \"$*\" >> \"$STUB_LOG\"\n\
             [ \"${STUB_NORUN:-}\" = 1 ] && exit 0\n\
             while [ \"$1\" != -- ]; do shift; done; shift\n\
             \"$@\"; exit 0",
        ),
    ] {
        let p = stub.path().join(name);
        std::fs::write(&p, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |args: &[&str], rc: &str| {
        let _ = std::fs::remove_file(&log);
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(format!("{root}/scripts/profile"))
            .args(args)
            .current_dir(stub.path())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    stub.path().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("HOME", stub.path())
            .env("STUB_LOG", &log)
            .env("STUB_RC", rc)
            // "norun": samply exits 0 without running the command.
            .env("STUB_NORUN", if rc == "norun" { "1" } else { "0" })
            .env("CARGO_TARGET_DIR", target.path());
        // ⟨TLS-323⟩ It refuses elsewhere (`starters_without_the_slot_refuse_off_x86_64`).
        let out = crate::on_host(&mut cmd, "x86_64")
            .output()
            .expect("spawn bash scripts/profile");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let exe = format!("{}/profiling/alsem", target.path().display());

    let (code, text) = run(
        &["--dry-run", "-o", "my out.gz", "alsem", "--x", "a b"],
        "0",
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!(
            "build: cargo build --manifest-path {root}/Cargo.toml --profile profiling --bin alsem\n"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "record: samply record --save-only --unstable-presymbolicate -o my\\ out.gz -- {exe} --x a\\ b\n"
        )),
        "{text}"
    );
    assert!(!log.exists(), "a dry run runs nothing");
    let (code, text) = run(&["--dry-run", "cargo"], "0");
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("usage: scripts/profile"), "{text}");
    let (code, text) = run(&["-o"], "0");
    assert_eq!(code, Some(2), "{text}");

    let (code, text) = run(&["-o", "p.json.gz", "alsem", "fingerprint", "ws"], "0");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("scripts/profile: wrote p.json.gz"), "{text}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(
        calls.contains(&format!(
            "cargo build --manifest-path {root}/Cargo.toml --profile profiling --bin alsem\n"
        )),
        "{calls}"
    );
    assert!(
        calls.contains("samply record --save-only --unstable-presymbolicate -o p.json.gz -- "),
        "{calls}"
    );
    assert!(calls.contains(&format!("{exe} fingerprint ws")), "{calls}");

    let (code, text) = run(&["-o", "p.json.gz", "alsem", "fingerprint", "ws"], "3");
    assert_eq!(code, Some(3), "{text}");
    assert!(
        text.contains("the profiled command exited 3: p.json.gz profiles a failed run"),
        "{text}"
    );
    assert!(!text.contains("wrote p.json.gz"), "{text}");

    // The command never ran (no exit status written): not a result either
    // (review r2, sol).
    let (code, text) = run(&["-o", "p.json.gz", "alsem", "fingerprint", "ws"], "norun");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("exit status is unavailable"), "{text}");
    assert!(!text.contains("wrote p.json.gz"), "{text}");

    // The profile itself keeps what samply reads: symbols and line tables.
    let cargo_toml =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    let section = cargo_toml
        .split("[profile.profiling]")
        .nth(1)
        .expect("a [profile.profiling] section")
        .split("\n[")
        .next()
        .unwrap();
    for want in [
        "inherits = \"release-fast\"",
        "debug = \"line-tables-only\"",
        "strip = false",
    ] {
        assert!(section.contains(want), "{want}: {section}");
    }
}

/// TLS-74: the summary's per-phase memory, from a hand-written run folder: each
/// phase's peak is the highest container sample in [start, end) with that
/// sample's gate MiB and `alsem` count; a sample at a phase's end second belongs
/// to the next phase; a timeline from before TLS-74 (no `engines=`) shows "?";
/// a phase that ended before the first sample prints nothing; peaks compare as
/// numbers (1000 over 900). ⟨TLS-516⟩ A sample taken during the speed timing has no
/// gate share: `?`, never 0, and the run's peak says so when it is that sample.
///
/// Mutation (2026-11-15): the window's end made inclusive (`<=`) -> phase a's
/// peak becomes b's first sample (900 MiB, 4 processes) and the test fails.
#[cfg(unix)]
#[test]
fn cdo_gate_summary_names_each_phases_peak_memory() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path();
    std::fs::write(
        logs.join("phases.times"),
        "90 start z\n95 end z\n100 start a\n110 end a\n110 start b\n130 end b\n130 start c\n140 end c\n140 start d\n150 end d\n",
    )
    .unwrap();
    std::fs::write(
        logs.join("memory.timeline"),
        "100 300 200 engines=1 alsem/1:150\n\
         104 500 450 engines=2 alsem/1:200 alsem/2:200\n\
         108 400 380 engines=2 alsem/1:190\n\
         110 900 880 engines=4 alsem/3:220\n\
         120 1000 950 engines=3 alsem/3:210\n\
         132 600 550 x/9:500\n\
         142 1100 ?\n",
    )
    .unwrap();
    std::fs::write(
        logs.join("memory.unreclaimable"),
        "1153433600 2147483648 ?\n",
    )
    .unwrap();
    for name in ["a", "b", "c", "d"] {
        std::fs::write(logs.join(format!("{name}.status")), "0 10\n").unwrap();
    }
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(format!("--summary={}", logs.display()))
        .output()
        .expect("spawn bash scripts/cdo-gate --summary");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = |phase: &str| {
        text.lines()
            .find(|l| l.contains(&format!("memory {phase} ")))
            .unwrap_or_else(|| panic!("no memory line for {phase}: {text}"))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(
        line("a").ends_with(
            "peak 500 MiB (container, unreclaimable), the gate 450 MiB, alsem processes 2"
        ),
        "{text}"
    );
    assert!(
        line("b").ends_with(
            "peak 1000 MiB (container, unreclaimable), the gate 950 MiB, alsem processes 3"
        ),
        "{text}"
    );
    assert!(
        line("c").ends_with(
            "peak 600 MiB (container, unreclaimable), the gate 550 MiB, alsem processes ?"
        ),
        "{text}"
    );
    assert!(
        line("d").ends_with(
            "peak 1100 MiB (container, unreclaimable), the gate ? MiB, alsem processes ?"
        ),
        "{text}"
    );
    assert!(!text.contains("memory z "), "{text}");
    assert!(
        text.contains("peak memory (container, unreclaimable) 1100 MiB of 2048 MiB"),
        "{text}"
    );
    assert!(text.contains("that was during the speed timing"), "{text}");
    assert!(!text.contains("own processes then"), "{text}");
}

/// TLS-32: the test phases' layout (`cdo-gate --layout` prints what
/// `plan_layout` decides, the decision the gate makes after `output_cdo`).
/// Lane 2 runs beside the impact phase when their need (impact's own worst 16,100 +
/// lib_cdo's 9,100 at its 2 threads (TLS-322) + 4,096 MiB) fits BOTH the host's
/// MemAvailable and the container's free memory (`memory.max` minus what cannot be
/// reclaimed); otherwise lane 2 runs after it; `CDO_GATE_SERIAL=1` wins over all. The host
/// is a hand-written meminfo (`CDO_GATE_MEMINFO`) and the container a
/// hand-written cgroup folder (`CDO_GATE_CGROUP`).
///
/// Mutations (2026-11-13): `plan_layout`'s container test dropped (host only)
/// -> the busy container is called parallel; an unreadable
/// container reported `unlimited` instead of `unknown` (fail open) -> "no
/// memory.stat" is called parallel; `container_free_mib` without its numeric
/// check -> `anon garbage` reads as 0 and is called parallel.
#[cfg(unix)]
#[test]
fn cdo_gate_runs_lane_two_beside_impact_only_with_the_memory() {
    const MIB: u64 = 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    // host MemAvailable and container use in MiB (`None`: no container limit).
    let layout = |host_mib: u64, used_mib: Option<u64>, serial: bool| {
        let case = dir.path().join(format!("{host_mib}-{used_mib:?}-{serial}"));
        std::fs::create_dir_all(&case).unwrap();
        std::fs::write(
            case.join("meminfo"),
            format!(
                "MemTotal: 98000000 kB\nMemAvailable: {} kB\n",
                host_mib * 1024
            ),
        )
        .unwrap();
        let max = used_mib.map_or("max".to_string(), |_| (49_152 * MIB).to_string());
        std::fs::write(case.join("memory.max"), format!("{max}\n")).unwrap();
        // 1 GiB of reclaimable slab on top, which must not count.
        std::fs::write(
            case.join("memory.stat"),
            format!(
                "anon {}\nshmem 0\nkernel {}\nslab_reclaimable {}\n",
                used_mib.unwrap_or(0) * MIB,
                1024 * MIB,
                1024 * MIB
            ),
        )
        .unwrap();
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg("--layout")
            .env("CDO_GATE_MEMINFO", case.join("meminfo"))
            .env("CDO_GATE_CGROUP", &case)
            .env("CDO_GATE_LAYOUT", "parallel");
        if serial {
            cmd.env("CDO_GATE_SERIAL", "1");
        }
        let out = cmd.output().expect("spawn bash scripts/cdo-gate --layout");
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let check = |host: u64, used: Option<u64>, serial: bool, want: &str| {
        let got = layout(host, used, serial);
        assert!(
            got.starts_with(want),
            "host {host} MiB, container use {used:?} MiB, serial {serial}: want {want:?}, got {got}"
        );
    };
    // Exactly the need is enough, one MiB short is not: in the container, then
    // on the host.
    let parallel = "parallel: lane 2 beside the impact phase";
    check(60_000, Some(49_152 - 29_296), false, parallel);
    check(60_000, Some(49_152 - 29_296 + 1), false, "sequential:");
    check(29_296, Some(2_000), false, parallel);
    check(29_295, Some(2_000), false, "sequential:");
    check(60_000, None, false, parallel); // no container limit: the host decides
    check(60_000, Some(2_000), true, "serial:");
    // An unknown container is no room (review r2, sol: fail closed): a
    // `memory.stat` that cannot be read, or a `memory.max` that is no number.
    let broken = dir.path().join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("memory.max"), format!("{}\n", 49_152 * MIB)).unwrap();
    let meminfo = broken.join("meminfo");
    std::fs::write(&meminfo, "MemAvailable: 62914560 kB\n").unwrap();
    let unknown = |dir: &std::path::Path| {
        let out = crate::clean_env::command("bash")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg("--layout")
            .env("CDO_GATE_MEMINFO", &meminfo)
            .env("CDO_GATE_CGROUP", dir)
            .env("CDO_GATE_LAYOUT", "parallel")
            .output()
            .expect("spawn bash scripts/cdo-gate --layout");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let got = unknown(&broken); // no memory.stat
    assert!(got.starts_with("sequential:"), "no memory.stat: {got}");
    std::fs::write(broken.join("memory.stat"), "anon 0\nkernel 0\n").unwrap();
    std::fs::write(broken.join("memory.max"), "garbage\n").unwrap();
    let got = unknown(&broken);
    assert!(
        got.starts_with("sequential:"),
        "a garbage memory.max: {got}"
    );
    // A malformed or partial memory.stat (review r3, sol: awk reads garbage as 0).
    std::fs::write(broken.join("memory.max"), format!("{}\n", 49_152 * MIB)).unwrap();
    for stat in ["anon garbage\nshmem 0\nkernel 0\n", "anon 0\nkernel 0\n"] {
        std::fs::write(broken.join("memory.stat"), stat).unwrap();
        let got = unknown(&broken);
        assert!(
            got.starts_with("sequential:"),
            "memory.stat {stat:?}: {got}"
        );
    }
}

/// ⟨TLS-322⟩ The one memory rule (`scripts/mem-floor`) land, cdo-slot and cdo-gate's
/// layout share: free memory is the host's MemAvailable AND the container's, the
/// default floor the container's limit - 4 GB, at most 20 (13 below 24 GB), 20 when the
/// limit cannot be read; no `memory.max` at all is no limit. Amounts are whole MiB,
/// never bytes: some awks print a large number with an exponent.
#[cfg(unix)]
#[test]
fn mem_floor_judges_host_and_container() {
    const GIB: u64 = 1 << 30;
    let dir = tempfile::tempdir().unwrap();
    let cg = dir.path().join("cg");
    std::fs::create_dir_all(&cg).unwrap();
    // An awk that prints 10 digits or more with an exponent.
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let awk = bin.join("awk");
    std::fs::write(
        &awk,
        "#!/bin/sh\nPATH=${PATH#*:}\nout=$(awk \"$@\") || exit\n[ -n \"$out\" ] || exit 0\n\
         [ ${#out} -lt 10 ] || out=$(printf '%.5e' \"$out\")\necho \"$out\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&awk, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // `<floor GB> <fits that floor> <container limit> <container free>`.
    let rule = |host_gib: u64, max: Option<&str>, anon: Option<u64>| {
        std::fs::write(
            dir.path().join("meminfo"),
            format!("MemAvailable: {} kB\n", host_gib << 20),
        )
        .unwrap();
        let _ = std::fs::remove_file(cg.join("memory.max"));
        let _ = std::fs::remove_file(cg.join("memory.stat"));
        if let Some(max) = max {
            std::fs::write(cg.join("memory.max"), format!("{max}\n")).unwrap();
        }
        if let Some(anon) = anon {
            std::fs::write(
                cg.join("memory.stat"),
                format!("anon {anon}\nshmem 0\nkernel 0\nslab_reclaimable 0\n"),
            )
            .unwrap();
        }
        let out = crate::clean_env::command("bash")
            .args([
                "-c",
                "source \"$1\"; f=$(mem_floor_gb); if mem_fits $((f * 1024)); then y=fits; \
                 else y=short; fi; echo \"$f $y $(container_limit_mib) $mem_container\"",
                "_",
                concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/mem-floor"),
            ])
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("CDO_GATE_MEMINFO", dir.path().join("meminfo"))
            .env("CDO_GATE_CGROUP", &cg)
            .output()
            .expect("spawn bash");
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    };
    let limit = |gib: u64| (gib * GIB).to_string();
    // A large container: 20 GB, from the host and from the container.
    let l48 = limit(48);
    assert_eq!(rule(20, Some(&l48), Some(28 * GIB)), "20 fits 49152 20480");
    assert_eq!(rule(19, Some(&l48), Some(0)), "20 short 49152 49152");
    let used = Some(28 * GIB + 1);
    assert_eq!(rule(60, Some(&l48), used), "20 short 49152 20479");
    // A small one: its limit - 4, from 1 to 13.
    let l12 = limit(12);
    assert_eq!(rule(60, Some(&l12), Some(4 * GIB)), "8 fits 12288 8192");
    let used = Some(4 * GIB + 1);
    assert_eq!(rule(60, Some(&l12), used), "8 short 12288 8191");
    assert_eq!(rule(60, Some(&limit(3)), Some(0)), "1 fits 3072 3072");
    // Below 24 GB never above 13 (TLS-493); 24 GB is a large one.
    assert_eq!(rule(60, Some(&limit(17)), Some(0)), "13 fits 17408 17408");
    assert_eq!(rule(60, Some(&limit(19)), Some(0)), "13 fits 19456 19456");
    let almost_24 = (24 * GIB - 1).to_string();
    assert_eq!(rule(60, Some(&almost_24), Some(0)), "13 fits 24575 24575");
    assert_eq!(rule(60, Some(&limit(24)), Some(0)), "20 fits 24576 24576");
    // No limit, said or by no file: the host alone.
    assert_eq!(rule(20, Some("max"), None), "20 fits unlimited unlimited");
    assert_eq!(rule(20, None, None), "20 fits unlimited unlimited");
    // Unreadable: the floor stays 20 and nothing fits.
    let unknown = "20 short unknown unknown";
    assert_eq!(rule(60, Some("garbage"), Some(0)), unknown);
    assert_eq!(rule(60, Some(""), Some(0)), unknown);
    assert_eq!(rule(60, Some(&l48), None), "20 short 49152 unknown");
}

/// ⟨TLS-325⟩ `mem_small`: a container whose limit is below 24 GB, or cannot be read, is
/// too small for a build beside a CDO hold; one of 24 GB or more, and a host with no
/// limit, is not.
#[cfg(unix)]
#[test]
fn mem_small_is_a_limit_below_24_gb_or_unreadable() {
    let cg = tempfile::tempdir().unwrap();
    let small = |max: Option<String>| {
        let file = cg.path().join("memory.max");
        let _ = std::fs::remove_file(&file);
        if let Some(max) = max {
            std::fs::write(&file, format!("{max}\n")).unwrap();
        }
        let out = crate::clean_env::command("bash")
            .args([
                "-c",
                "source \"$1\"; if mem_small; then echo small; else echo big; fi",
                "_",
                concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/mem-floor"),
            ])
            .env("CDO_GATE_CGROUP", cg.path())
            .output()
            .expect("spawn bash");
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    };
    let mib = |n: u64| Some((n << 20).to_string());
    for max in [mib(17 << 10), mib(24 * 1024 - 1), Some("garbage".into())] {
        assert_eq!(small(max.clone()), "small", "{max:?}");
    }
    for max in [mib(24 << 10), mib(48 << 10), Some("max".into()), None] {
        assert_eq!(small(max.clone()), "big", "{max:?}");
    }
}

/// TLS-32 review r3-r4 (sol): a TERM sent to the gate's PID alone, during its
/// build phase, stops the gate at once (exit 130) and the phase's processes
/// with it. A stub `cargo` first on `PATH` sleeps (as a long build would) and
/// writes its PID; the gate runs `--no-speed` on an empty folder.
///
/// Mutation (2026-11-13): `run_phase` back to a foreground pipeline -> the
/// trap waits for the build, and the gate misses its deadline.
///
/// ⟨TLS-64⟩ The waits are 120 s, the stub's build 600 s: a gate that stops at
/// once takes about a second idle, but a 20 s deadline failed a landing gate at
/// host load ~500 (TLS-58's, 2026-11-14). A gate that waits for the build
/// still misses 120 s by far, and so does a build process that survives it.
#[cfg(target_os = "linux")]
#[test]
fn cdo_gate_stops_at_once_on_term_during_its_build() {
    use std::os::unix::fs::PermissionsExt;
    let stub = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let pid_file = stub.path().join("cargo.pid");
    std::fs::write(
        stub.path().join("cargo"),
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 600\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        stub.path().join("cargo"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        stub.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    use std::os::unix::process::CommandExt;
    // ⟨TLS-512⟩ In a checkout that names no grammar: the gate runs only with the one its checkout names.
    let checkout = Psub::new(&[]);
    let mut gate = crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .arg(checkout.repo().join("scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg("--no-speed")
        .arg(ws.path())
        .env("PATH", path)
        .env("HOME", stub.path())
        .env("CARGO_TARGET_DIR", target.path())
        // A slot of its own (TLS-60): never the tentacle's real one.
        .env("CDO_SLOT_DIR", target.path().join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // Its own process group, so the guard below can end all of it.
        .process_group(0)
        .spawn()
        .expect("spawn bash scripts/cdo-gate");
    let gate_pid = gate.id() as i32;
    // Whatever way this test ends, nothing of the gate outlives it (a panic
    // would otherwise leave the gate calling the 600 s stub phase after phase,
    // Fable r1). The TERM below still goes to the gate's PID alone.
    struct KillGroup(i32);
    impl Drop for KillGroup {
        fn drop(&mut self) {
            // SAFETY: SIGKILL to the process group this test created.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
        }
    }
    let _group = KillGroup(gate_pid);
    // Every wait below; far under the stub's 600 s build.
    let limit = std::time::Duration::from_secs(120);
    // The build phase is running when the stub's PID file reads as a number
    // (the shell creates the file before it writes it). A gate that ends
    // before its build fails at once, with its exit.
    let started = std::time::Instant::now();
    let build_pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            break pid;
        }
        if let Some(s) = gate.try_wait().unwrap() {
            panic!("the gate ended before its build phase: {s}");
        }
        assert!(
            started.elapsed() < limit,
            "the gate never reached its build phase within {limit:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // SAFETY: plain kill(2) on a child process this test owns.
    assert_eq!(unsafe { libc::kill(gate_pid, libc::SIGTERM) }, 0);
    let termed = std::time::Instant::now();
    let deadline = termed + limit;
    let status = loop {
        if let Some(s) = gate.try_wait().unwrap() {
            break s;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the gate did not stop within {limit:?} of a TERM"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(130));
    // The build's process dies of the gate's TERM (a zombie counts as dead);
    // under load that can take a while, so poll instead of one fixed pause.
    let alive = || {
        // SAFETY: signal 0 only probes whether the process exists.
        let exists = unsafe { libc::kill(build_pid, 0) } == 0;
        exists
            && std::fs::read_to_string(format!("/proc/{build_pid}/stat"))
                .is_ok_and(|s| !s.contains(") Z "))
    };
    while alive() {
        assert!(
            termed.elapsed() < limit,
            "the build phase's process was still alive {limit:?} after the TERM"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    eprintln!("gate stopped {:?} after the TERM", termed.elapsed());
}

/// TLS-34 review r1 (sol): no test here may write the real speed cache
/// (`~/.cache/al-sem/cdo-speed`). A test that builds or warms through
/// `cdo-speed` would leave a stub binary there, and a later gate could time
/// against it as its base. Every `cdo-speed` run in this file sets
/// `ALSEM_SPEED_CACHE` before it runs (`.output()` / `.spawn()`).
///
/// Mutation (2026-11-13): drop `ALSEM_SPEED_CACHE` from
/// `speed_build_uses_the_gate_release_folder` -> named here.
#[test]
fn speed_tests_never_use_the_real_cache() {
    let text = include_str!("gate_scripts.rs");
    let needle = concat!("\"/scripts/", "cdo-speed\"");
    let mut missing = Vec::new();
    for (i, part) in text.split(needle).enumerate().skip(1) {
        let run = part.split([';']).next().unwrap_or(part);
        // Only a statement that runs the script (a copy of it is no run).
        let Some(until) = [".output()", ".spawn()"]
            .iter()
            .filter_map(|end| run.find(end))
            .min()
        else {
            continue;
        };
        if !run[..until].contains("ALSEM_SPEED_CACHE") {
            missing.push(format!(
                "run #{i}: {}",
                run.lines().take(3).collect::<Vec<_>>().join(" ")
            ));
        }
    }
    assert!(
        missing.is_empty(),
        "cdo-speed runs without ALSEM_SPEED_CACHE:\n{}",
        missing.join("\n")
    );
}

/// ⟨TLS-198⟩ What a stub `cargo -V` prints, and the shell line that prints it
/// (first in every stub cargo of these tests: the key's compiler identity asks).
#[cfg(target_os = "linux")]
const CARGO_V_OUT: &str = "cargo 1.96.0 (stub)\n";
#[cfg(target_os = "linux")]
const CARGO_V: &str = "[ \"$1\" = -V ] && { echo 'cargo 1.96.0 (stub)'; exit 0; }\n";
/// ⟨TLS-307⟩ A stub cargo's build probe: with `BUILD_LOG` set it logs `start <ns>
/// <its CARGO_TARGET_DIR>` and whether `.cdo-speed-build.lock` there is held by
/// another open (`lock-held`, `lock-free`); with `BUILD_GO` set it then waits for
/// that file.
#[cfg(target_os = "linux")]
const CARGO_PROBE: &str = "[ -n \"$BUILD_LOG\" ] && { echo \"start $(date +%s%N) $CARGO_TARGET_DIR\"; flock -n -E 75 \"$CARGO_TARGET_DIR/.cdo-speed-build.lock\" true; case $? in 0) echo lock-free ;; 75) echo lock-held ;; *) echo lock-error ;; esac; } >> \"$BUILD_LOG\"\n[ -n \"$BUILD_GO\" ] && timeout 300 sh -c 'until [ -e \"$0\" ]; do sleep 0.05; done' \"$BUILD_GO\"\n";
/// ⟨TLS-198⟩ The throwaway repo's `rust-toolchain.toml`.
#[cfg(target_os = "linux")]
const TOOLCHAIN_FILE: &str = "[toolchain]\nchannel = \"1.96.0\"\n";

/// ⟨TLS-198⟩ cdo-speed's `toolchain_id` over given outputs of `rustc -vV`,
/// `cargo -V`, `cc --version`: `-r` + the first 12 hex digits of SHA-256 over
/// each output as `<length>\0<bytes>`. Restated here so a test pins the key's
/// shape, not whatever the script computes.
#[cfg(target_os = "linux")]
fn toolchain_digest(outputs: &[&[u8]]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for out in outputs {
        h.update(format!("{}\0", out.len()).as_bytes());
        h.update(out);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("-r{}", &hex[..12])
}

/// A throwaway checkout for TLS-34's tests: a git repo holding a copy of
/// `scripts/cdo-speed` (which finds its repo from its own path) and one file,
/// committed; a grammar clone (another git repo, `TREE_SITTER_AL_PATH`); a stub
/// `cargo` that builds a placeholder `alsem` (or fails); an empty workspace; a
/// base binary. Runs never touch the real checkout or cache.
#[cfg(target_os = "linux")]
struct Throwaway {
    dir: tempfile::TempDir,
}

/// ⟨TLS-198⟩ The speed cache's grammar snapshots are read-only: give write access
/// back, or the temporary folder could not be removed.
#[cfg(target_os = "linux")]
impl Drop for Throwaway {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(self.dir.path())
            .status();
    }
}

#[cfg(target_os = "linux")]
impl Throwaway {
    fn new() -> Throwaway {
        use std::os::unix::fs::PermissionsExt;
        let t = Throwaway {
            dir: tempfile::tempdir().unwrap(),
        };
        for repo in ["repo", "grammar"] {
            std::fs::create_dir_all(t.path(repo)).unwrap();
            t.git(repo, &["init", "-q"]);
            std::fs::write(t.path(repo).join("a.txt"), "one\n").unwrap();
        }
        std::fs::create_dir_all(t.path("repo/scripts")).unwrap();
        // TLS-190: cdo-speed imports the suspend reader from its own folder.
        // ⟨TLS-267⟩ `--warm` asks the cdo-slot beside it (`enter`; clean_env's
        // throwaway slot folder).
        // ⟨TLS-289 r1⟩ The copy of cdo-slot defaults to this checkout's
        // `default-slot` folder, not the host's real slot: a run that loses its
        // CDO_SLOT_DIR (the 2026-12-10 incident) lands there, where
        // `speed_tests_see_no_host_timing` watches. ⟨TLS-307⟩ cdo-speed names no
        // slot folder of its own any more: it only runs the cdo-slot beside it.
        // ⟨TLS-349⟩ Only the folder's default is replaced, not the real folder the copy
        // check compares with (the copy's `default-slot` is then never "real"). The copy
        // carries cdo-slot's whole compared set.
        let real_default = "${CDO_SLOT_DIR:-/work/.al-sem/cdo-slot}";
        let own_default = format!("${{CDO_SLOT_DIR:-{}}}", t.path("default-slot").display());
        let set = crate::cdo_slot::slot_files();
        for f in ["cdo-speed", "suspend_log.py", "target_heal.py"]
            .into_iter()
            .chain(set.iter().map(String::as_str))
        {
            let text =
                std::fs::read_to_string(format!("{}/scripts/{f}", env!("CARGO_MANIFEST_DIR")))
                    .unwrap();
            if f == "cdo-slot" {
                assert!(text.contains(real_default), "{f} names no default slot");
            }
            let dest = t.path(&format!("repo/scripts/{f}"));
            std::fs::write(&dest, text.replace(real_default, &own_default)).unwrap();
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // ⟨TLS-198⟩ The stub rustc prints the toolchain file of the folder it runs
        // in, as rustup resolves one: the key's probe folder must hold the commit's.
        std::fs::write(t.path("repo/rust-toolchain.toml"), TOOLCHAIN_FILE).unwrap();
        // ⟨TLS-357⟩ The repo names the grammar's commit (stamp and sidecar), as every
        // revision cdo-speed builds must.
        let g1 = crate::grammar_commit(&t.path("grammar"), "g1", "g1");
        crate::stamp_grammar(&t.path("repo"), &g1[..8], "g1");
        t.commit("repo");
        std::fs::create_dir_all(t.path("ws")).unwrap();
        std::fs::create_dir_all(t.path("bin-ok")).unwrap();
        std::fs::create_dir_all(t.path("bin-fail")).unwrap();
        std::fs::create_dir_all(t.path("tools")).unwrap();
        // ⟨TLS-198⟩ Both cargos answer `-V` (the key's compiler identity) and
        // nothing else then.
        std::fs::write(
            t.path("bin-ok/cargo"),
            // `EDIT_DURING_BUILD`: a file the "build" changes (the sources
            // moving under a build). `SEEN`: where the build records the
            // grammar folder it was given. ⟨TLS-308⟩ The edit is a TOML comment:
            // a Cargo config it edits still parses for target_heal's layout check.
            // ⟨TLS-307⟩ `BUILD_LOG`, `BUILD_GO`: [`CARGO_PROBE`]. ⟨TLS-316⟩ `META_TD`:
            // the target dir `cargo metadata` answers (unset or empty: no answer);
            // `META_LOG` gets the folder each such call ran in.
            format!("#!/bin/sh\n{CARGO_V}[ \"$1\" = metadata ] && {{ [ -z \"$META_LOG\" ] || pwd -P >> \"$META_LOG\"; [ -z \"$META_TD\" ] || echo \"{{\\\"target_directory\\\":\\\"$META_TD\\\"}}\"; exit 0; }}\n{CARGO_PROBE}[ -n \"$EDIT_DURING_BUILD\" ] && echo '# edit' >>\"$EDIT_DURING_BUILD\"\n[ -n \"$SEEN\" ] && echo \"$TREE_SITTER_AL_PATH\" >> \"$SEEN\"\n{}", build_built()),
        )
        .unwrap();
        std::fs::write(
            t.path("bin-fail/cargo"),
            // ⟨TLS-198⟩ It leaves a target folder, as a real failed build does.
            format!(
                "#!/bin/sh\n{CARGO_V}[ -n \"$EDIT_DURING_BUILD\" ] && echo '# edit' >>\"$EDIT_DURING_BUILD\"\n[ -n \"$CARGO_TARGET_DIR\" ] && mkdir -p \"$CARGO_TARGET_DIR/release-fast\"\nexit 1\n"
            ),
        )
        .unwrap();
        // ⟨TLS-198⟩ The other compilers and rustup print their `.txt` file, so
        // a test changes what they report by writing it.
        for (tool, text) in [
            ("rustc", "rustc 1.96.0 (stub)\n"),
            ("cc", "cc (stub) 14\n"),
            ("rustup", "no overrides\n"),
        ] {
            // rustup also prints `rustup-late.txt` once `rustup-armed` is not
            // empty (a stub cargo arms it with `EDIT_DURING_BUILD`).
            let here = match tool {
                "rustc" => "cat rust-toolchain.toml 2>/dev/null || true\n",
                "rustup" => {
                    "[ -s \"$(dirname \"$0\")/rustup-armed\" ] && cat \"$(dirname \"$0\")/rustup-late.txt\" || true\n"
                }
                _ => "",
            };
            std::fs::write(
                t.path(&format!("tools/{tool}")),
                format!("#!/bin/sh\ncat \"$(dirname \"$0\")/{tool}.txt\"\n{here}"),
            )
            .unwrap();
            std::fs::write(t.path(&format!("tools/{tool}.txt")), text).unwrap();
        }
        for c in [
            "bin-ok/cargo",
            "bin-fail/cargo",
            "tools/rustc",
            "tools/cc",
            "tools/rustup",
        ] {
            std::fs::set_permissions(t.path(c), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(t.path("base-alsem"), b"placeholder").unwrap();
        // ⟨TLS-198⟩ ci-steps' build folder as built with these compilers (else
        // the first working-tree build cleans it and keeps nothing).
        t.stamp();
        t
    }

    /// ⟨TLS-198⟩ Stamp `target/gate-release` with the current stub compilers.
    fn stamp(&self) {
        std::fs::create_dir_all(self.path("target/gate-release")).unwrap();
        std::fs::write(self.stamp_file(), format!("{}\n", self.rid())).unwrap();
    }

    fn stamp_file(&self) -> std::path::PathBuf {
        self.path("target/gate-release/.cdo-speed-toolchain")
    }

    fn path(&self, rel: &str) -> std::path::PathBuf {
        self.dir.path().join(rel)
    }

    /// Through `crate::git::run` (scratch git: no hook variable, no system or
    /// user config, a fixed identity), as every test-made repo must (review
    /// r1, Opus; `tests/common/git.rs`).
    fn git(&self, repo: &str, args: &[&str]) -> String {
        let out = crate::git::run(&self.path(repo), args);
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, repo: &str) {
        self.git(repo, &["add", "-A"]);
        self.git(repo, &["commit", "-q", "-m", "c"]);
    }

    /// The cache key a kept binary of the repo's HEAD gets: build tree + grammar +
    /// compilers. ⟨TLS-377⟩ The build tree is HEAD's tree without the inert paths
    /// (`build_tree_id`), never HEAD's tree itself.
    fn key(&self) -> String {
        format!(
            "{}-g{}{}",
            self.build_tree_id(),
            &self.named_grammar("HEAD")[..12],
            self.rid()
        )
    }

    /// ⟨TLS-377⟩ cdo-speed's `build_tree_id`, computed here on its own (the test's
    /// statement of the rule): the sha256 of `git ls-tree -r -z --full-tree HEAD`'s
    /// records less `CHANGELOG.md` and Markdown under `docs/`, prefixed `b1`.
    fn build_tree_id(&self) -> String {
        self.build_tree_id_of("repo")
    }

    /// `build_tree_id` of the checkout at `repo` (a folder under the throwaway).
    fn build_tree_id_of(&self, repo: &str) -> String {
        use sha2::{Digest, Sha256};
        let out = crate::git::run(
            &self.path(repo),
            &["ls-tree", "-r", "-z", "--full-tree", "HEAD"],
        );
        assert!(out.status.success());
        let mut h = Sha256::new();
        for rec in out.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            // This statement leaves symlinks out of its model: a test with one judges
            // cdo-speed by what it reuses, never through this key.
            assert!(
                !rec.starts_with(b"120000 ") && !rec.starts_with(b"160000 "),
                "key() does not model a symlink or a submodule"
            );
            let tab = rec.iter().position(|b| *b == b'\t').unwrap();
            let path = String::from_utf8_lossy(&rec[tab + 1..]);
            if path == "CHANGELOG.md" || (path.starts_with("docs/") && path.ends_with(".md")) {
                continue;
            }
            h.update(rec);
            h.update([0u8]);
        }
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        format!("b1{hex}")
    }

    /// ⟨TLS-198⟩ The folder of HEAD's binaries under `bin/`: commit + grammar +
    /// compilers.
    fn bin(&self, cache: &std::path::Path) -> std::path::PathBuf {
        cache.join("bin").join(self.key_of("HEAD"))
    }

    /// ⟨TLS-357⟩ The grammar part is the commit HEAD's stamp names (the repo's own
    /// commits never change it unless a test restamps), not the clone's HEAD.
    fn key_of(&self, rev: &str) -> String {
        let name = self.git("repo", &["rev-parse", rev]);
        format!(
            "{name}-g{}{}",
            &self.named_grammar("HEAD")[..12],
            self.rid()
        )
    }

    /// ⟨TLS-357⟩ The full grammar commit `rev`'s stamp names, resolved in the clone.
    fn named_grammar(&self, rev: &str) -> String {
        let stamp = self.git(
            "repo",
            &["show", &format!("{rev}:src/engine/gate/cache_prune.rs")],
        );
        let hex = stamp
            .rsplit("-native")
            .nth(1)
            .and_then(|s| s.rsplit('-').next())
            .unwrap();
        self.git("grammar", &["rev-parse", &format!("{hex}^{{commit}}")])
    }

    /// ⟨TLS-198⟩ The key's `-r` part for the stub compilers' current text.
    fn rid(&self) -> String {
        let read = |f: &str| std::fs::read(self.path(&format!("tools/{f}.txt"))).unwrap();
        let rustc = [read("rustc"), TOOLCHAIN_FILE.as_bytes().to_vec()].concat();
        toolchain_digest(&[&rustc, CARGO_V_OUT.as_bytes(), &read("cc")])
    }

    /// `cdo-speed <args>` in the throwaway repo with `cache`, the stub cargo
    /// (`ok` or failing), and `extra` env: (exit code, output).
    fn speed(
        &self,
        args: &[&str],
        cache: &std::path::Path,
        ok: bool,
        extra: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let mut cmd = Self::python3();
        cmd.arg(self.path("repo/scripts/cdo-speed")).args(args);
        self.run(cmd, cache, ok, extra)
    }

    /// `python3` with the host's suspend log and slot kept out
    /// (sleep_log_isolation's tripwire reads each function alone); `run` sets
    /// the rest.
    fn python3() -> std::process::Command {
        crate::clean_env::command("python3")
    }

    /// ⟨TLS-198⟩ `cached_binary(<repo>, "HEAD", extra=("aldump",))` called from
    /// Python, in `speed`'s environment: the `extra` binaries `cdo-before-after`
    /// asks for, which no cdo-speed command line does.
    fn cached_with_aldump(
        &self,
        cache: &std::path::Path,
        ok: bool,
        extra: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let scripts = self.path("repo/scripts");
        let code = format!(
            "import importlib.machinery as m, importlib.util as u, sys\n\
             sys.path.insert(0, {s:?})\n\
             l = m.SourceFileLoader('s', {s:?} + '/cdo-speed')\n\
             s = u.module_from_spec(u.spec_from_loader('s', l))\n\
             l.exec_module(s)\n\
             with open({log:?}, 'a') as f:\n    s.cached_binary({repo:?}, 'HEAD', f, extra=('aldump',))\n",
            s = scripts.to_str().unwrap(),
            log = self.path("py-build.log").to_str().unwrap(),
            repo = self.path("repo").to_str().unwrap(),
        );
        let mut cmd = Self::python3();
        cmd.arg("-c").arg(code);
        self.run(cmd, cache, ok, extra)
    }

    fn run(
        &self,
        cmd: std::process::Command,
        cache: &std::path::Path,
        ok: bool,
        extra: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let run = self
            .prepare(cmd, cache, ok, extra)
            .output()
            .expect("spawn python3 cdo-speed");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        (run.status.code(), text)
    }

    /// ⟨TLS-307⟩ `speed`'s command, not started (a test that spawns it).
    fn speed_cmd(
        &self,
        args: &[&str],
        cache: &std::path::Path,
        ok: bool,
        extra: &[(&str, &str)],
    ) -> std::process::Command {
        let mut cmd = Self::python3();
        cmd.arg(self.path("repo/scripts/cdo-speed")).args(args);
        self.prepare(cmd, cache, ok, extra)
    }

    fn prepare(
        &self,
        mut cmd: std::process::Command,
        cache: &std::path::Path,
        ok: bool,
        extra: &[(&str, &str)],
    ) -> std::process::Command {
        let stub = self.path(if ok { "bin-ok" } else { "bin-fail" });
        // A clean environment: an inherited build override (RUSTFLAGS, a
        // profile override, CFLAGS) would make every key `None` (review r2, sol).
        // Stricter than `crate::clean_env` (its own HOME, no toolchain homes).
        // ⟨TLS-289⟩ Through clean_env, not a bare `env_clear()`: that one left no
        // CDO_SLOT_DIR, so `--warm`'s `cdo-slot enter --wait` read the host's
        // real slot and waited 16 min on the host's timing, which in turn
        // waited on this test's `ci-steps test`.
        crate::clean_env::clean_env(&mut cmd)
            .env_remove("RUSTUP_HOME")
            .env_remove("CARGO_HOME")
            .env_remove("TMPDIR");
        cmd
            // From the throwaway folder: a relative `TREE_SITTER_AL_PATH` of
            // `grammar` then names a real clone for git (not for the build).
            .current_dir(self.dir.path())
            .env("HOME", self.path("home"))
            .env("ALSEM_SPEED_CACHE", cache)
            .env("CARGO_TARGET_DIR", self.path("target"))
            .env("TREE_SITTER_AL_PATH", self.path("grammar"))
            .env(
                "PATH",
                format!(
                    "{}:{}:{}",
                    stub.display(),
                    self.path("tools").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            );
        for (k, v) in extra {
            cmd.env(k, v);
        }
        // ⟨TLS-322⟩ On x86-64: a timed slot is refused elsewhere.
        crate::on_host(&mut cmd, "x86_64");
        cmd
    }

    /// A stub server at `stub-base`, and the environment of a run that times it.
    fn timed_env(&self) -> Vec<(&'static str, String)> {
        use std::os::unix::fs::PermissionsExt;
        let stub = self.path("stub-base");
        std::fs::write(&stub, SPEED_STUB).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(self.path("stub-state")).unwrap();
        std::fs::write(
            self.path("pressure"),
            "some avg10=1.00 avg60=1.00 avg300=1.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
        )
        .unwrap();
        std::fs::write(self.path("loadavg"), "0.1").unwrap();
        std::fs::write(self.path("suspended"), "0").unwrap();
        let s = |p: &str| self.path(p).to_str().unwrap().to_string();
        vec![
            // Never the real CDO slot: a throwaway one, ended with this test.
            ("CDO_SLOT_DIR", s("slot")),
            ("CDO_SLOT_MEM_MIN_GB", "0".into()),
            ("CDO_SLOT_POLL_S", "1".into()),
            ("CDO_SLOT_BUILD_NAMES", "tls89-none".into()),
            ("CDO_SLOT_BUILD_SCRIPTS", "tls89-none".into()),
            (
                "CDO_SLOT_TEST_KEEPER_OWNER",
                crate::clean_env::test_process_mark().into(),
            ),
            ("CDO_SPEED_INSTR", "0".into()),
            ("STUB_DIR", s("stub-state")),
            ("STUB_BUILD_S", "0.1".into()),
            ("CDO_SPEED_LOADAVG_FILE", s("loadavg")),
            ("CDO_SPEED_PRESSURE_FILE", s("pressure")),
            ("CDO_SPEED_HOST_PRESSURE_FILE", s("pressure")),
            ("CDO_SPEED_CALM_PRESSURE", "25".into()),
            ("CDO_HOST_SUSPENDED_FILE", s("suspended")),
        ]
    }

    /// The working tree's build (`--build-only`); whether it kept a binary
    /// under the current key in `cache`.
    fn build_keeps(&self, cache: &std::path::Path, extra: &[(&str, &str)]) -> bool {
        let ws = self.path("ws");
        let base = self.path("base-alsem");
        let out = self.path("out");
        let (code, text) = self.speed(
            &[
                ws.to_str().unwrap(),
                "--build-only",
                "--base-exe",
                base.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            cache,
            true,
            extra,
        );
        assert_eq!(code, Some(0), "{text}");
        // The script's own word (the key's format is pinned once, in the clean
        // case of `speed_build_keeps_a_binary_only_for_a_clean_tree_and_grammar`).
        text.contains("kept the working tree's binary")
    }
}

/// TLS-34: the working tree's build keeps its binary under (tree, grammar)
/// only when nothing else went into it: a clean work tree, no Rust flags. Each
/// case in a throwaway checkout. ⟨TLS-357⟩ The grammar clone's own state (a
/// change, an untracked or ignored file, a relative path) is no input any more:
/// the build reads a snapshot of the commit the tree names, so those rows keep
/// (the grammar mutations below are TLS-198's, of code TLS-357 removed).
///
/// Mutations (2026-11-13): `working_tree_key` without its status check -> the
/// tracked change keeps a binary; the grammar's status with
/// `--untracked-files=no` -> the untracked `scanner.c` keeps one; `grammar_rev`
/// (`build_key` before TLS-198) without its absolute-path check -> the relative grammar path keeps one
/// (the run's folder is the throwaway's, so git finds that clone);
/// `CFLAGS` out of `BUILD_ENV_EXACT` -> the C-flags case keeps one; the key
/// after the build not compared (`key = key_before`) -> the edited-during-build
/// case keeps one; `record_tree_binary` not catching `OSError` -> the unwritable
/// cache exits 1 (a speed failure) and `build_keeps`' exit assert fails.
/// Planned (TLS-198 r2, next build turn): `working_tree_key` without
/// `grammar_src_ignored` -> the ignored `src/scanner.cc` keeps one;
/// the `rmtree` of `release-fast` dropped -> `old.o` stays; `stamp_gate_release`
/// not called -> the stamp assert fails. Review r3: the compilers' check after
/// the build dropped (`if False:`) -> the cc-during rows leave a stamp. Review
/// r4: the stamp's delete before the build dropped -> the failed-build row
/// finds the stamp. TLS-302 (the clean rebuild's binary is kept, where TLS-198
/// kept none): /work/.al-sem/tools-notes/tls302/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_build_keeps_a_binary_only_for_a_clean_tree_and_grammar() {
    let t = Throwaway::new();
    let cache = |name: &str| t.path(&format!("cache-{name}"));
    assert!(
        t.build_keeps(&cache("clean"), &[]),
        "precondition: a clean tree keeps"
    );
    assert_eq!(
        std::fs::read(cache("clean").join("trees").join(t.key()).join("alsem")).unwrap(),
        built()
    );
    // A tracked change.
    std::fs::write(t.path("repo/a.txt"), "two\n").unwrap();
    assert!(
        !t.build_keeps(&cache("tracked"), &[]),
        "a tracked change kept a binary"
    );
    t.git("repo", &["checkout", "-q", "--", "a.txt"]);
    // An untracked file outside .gitignore.
    std::fs::write(t.path("repo/new.txt"), "x\n").unwrap();
    assert!(
        !t.build_keeps(&cache("untracked"), &[]),
        "an untracked file kept a binary"
    );
    std::fs::remove_file(t.path("repo/new.txt")).unwrap();
    // ⟨TLS-357⟩ A modified grammar clone keeps: the build reads a snapshot of the
    // commit the tree names, never the clone's files (each grammar row below too).
    std::fs::write(t.path("grammar/a.txt"), "two\n").unwrap();
    assert!(
        t.build_keeps(&cache("grammar"), &[]),
        "a modified grammar clone stopped the keeping"
    );
    t.git("grammar", &["checkout", "-q", "--", "a.txt"]);
    // Rust flags or a profile override.
    assert!(!t.build_keeps(&cache("flags"), &[("RUSTFLAGS", "-Ctarget-cpu=native")]));
    assert!(!t.build_keeps(
        &cache("profile"),
        &[("CARGO_PROFILE_RELEASE_FAST_LTO", "off")]
    ));
    // C flags (the grammar's parser is C), a target's Rust flags (review r2, sol).
    assert!(!t.build_keeps(&cache("cflags"), &[("CFLAGS", "-O0")]));
    // cc-rs's host spelling (review r3, sol); `HOSTNAME` alone is no override.
    assert!(!t.build_keeps(&cache("host-cflags"), &[("HOST_CFLAGS", "-O0")]));
    assert!(t.build_keeps(&cache("hostname"), &[("HOSTNAME", "box")]));
    assert!(!t.build_keeps(
        &cache("target-flags"),
        &[(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            "-Copt-level=0"
        )]
    ));
    // An untracked file in the grammar clone: no input of the snapshot.
    std::fs::write(t.path("grammar/scanner.c"), "int x;\n").unwrap();
    assert!(
        t.build_keeps(&cache("grammar-untracked"), &[]),
        "an untracked grammar file stopped the keeping"
    );
    std::fs::remove_file(t.path("grammar/scanner.c")).unwrap();
    // A relative grammar path: the clone is found from the run's folder, and only its
    // objects are read.
    assert!(
        t.build_keeps(&cache("relative"), &[("TREE_SITTER_AL_PATH", "grammar")]),
        "a relative grammar path stopped the keeping"
    );
    // Another toolchain than the tree's pin (review r1, Opus).
    assert!(!t.build_keeps(&cache("toolchain"), &[("RUSTUP_TOOLCHAIN", "nightly")]));
    // The sources changed during the build: the key after is not the key before.
    let a = t.path("repo/a.txt");
    assert!(
        !t.build_keeps(
            &cache("during"),
            &[("EDIT_DURING_BUILD", a.to_str().unwrap())]
        ),
        "a build whose sources changed under it kept a binary"
    );
    t.git("repo", &["checkout", "-q", "--", "a.txt"]);
    // A cache that cannot be written only skips the keeping: the speed check
    // still exits 0 (`build_keeps` asserts it; review r1, Opus).
    std::fs::write(t.path("not-a-folder"), "x").unwrap();
    assert!(!t.build_keeps(&t.path("not-a-folder"), &[]));
    // ⟨TLS-359⟩ The lock can be written but `grammar/` can't: the snapshot goes into the
    // run's own folder (exit 0, asserted by `build_keeps`), the binary is still kept, and
    // nothing lands in `grammar/`.
    {
        use std::os::unix::fs::PermissionsExt;
        let ro = cache("ro-grammar");
        std::fs::create_dir_all(ro.join("grammar")).unwrap();
        std::fs::set_permissions(ro.join("grammar"), std::fs::Permissions::from_mode(0o555))
            .unwrap();
        assert!(
            t.build_keeps(&ro, &[]),
            "a read-only grammar/ stopped the keeping"
        );
        assert_eq!(std::fs::read_dir(ro.join("grammar")).unwrap().count(), 0);
        std::fs::set_permissions(ro.join("grammar"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        // A full disk: tar's extract into this cache's `grammar/` fails (a stub `tar` on
        // PATH; every other extract is the real tar's). The same way out, and no
        // half-made `.incoming-*` folder stays (an empty `grammar/` also shows the stub
        // fired: else the snapshot would be there).
        let full = cache("full-disk");
        let real_tar = std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .map(|d| std::path::Path::new(d).join("tar"))
            .find(|p| p.is_file())
            .expect("a tar on PATH");
        let stub = t.path("tools/tar");
        std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\ncase \"$*\" in *{:?}*) cat >/dev/null; exit 1 ;; esac\nexec {:?} \"$@\"\n",
                format!("{}/grammar/", full.display()),
                real_tar
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let kept = t.build_keeps(&full, &[]);
        std::fs::remove_file(&stub).unwrap();
        assert!(kept, "a failed extract stopped the keeping");
        assert_eq!(
            std::fs::read_dir(full.join("grammar")).unwrap().count(),
            0,
            "a half-made snapshot stayed, or the stub never fired"
        );
    }
    // ⟨TLS-198⟩ An ignored file under the grammar's `src/` (build.rs compiles an
    // added `src/scanner.cc`): ⟨TLS-357⟩ not in the snapshot, so it keeps, and the
    // snapshot the build got holds no such file.
    std::fs::write(t.path("grammar/.gitignore"), "src/scanner.cc\n").unwrap();
    t.commit("grammar");
    std::fs::write(t.path("grammar/src/scanner.cc"), "int x;\n").unwrap();
    assert_eq!(
        t.git("grammar", &["status", "--porcelain"]),
        "",
        "precondition: the file is ignored"
    );
    let seen = t.path("seen-ignored");
    assert!(
        t.build_keeps(
            &cache("grammar-ignored"),
            &[("SEEN", seen.to_str().unwrap())]
        ),
        "an ignored grammar src file stopped the keeping"
    );
    let snap = std::fs::read_to_string(&seen).unwrap();
    let snap = std::path::Path::new(snap.trim());
    assert!(
        snap.starts_with(cache("grammar-ignored").join("grammar"))
            && snap.join("src/node-types.json").exists()
            && !snap.join("src/scanner.cc").exists(),
        "the build read {}",
        snap.display()
    );
    std::fs::remove_file(t.path("grammar/src/scanner.cc")).unwrap();
    // ⟨TLS-198⟩ cc changed during the working tree's build, with the folder
    // stamped and unstamped: nothing kept, and no stamp left (the next run
    // cleans the folder; review r3, sol).
    let cc = t.path("tools/cc.txt");
    for stamped in [true, false] {
        if !stamped {
            std::fs::remove_file(t.stamp_file()).unwrap();
        }
        assert!(
            !t.build_keeps(
                &cache("cc-during"),
                &[("EDIT_DURING_BUILD", cc.to_str().unwrap())]
            ),
            "a build whose compilers changed kept a binary (stamped {stamped})"
        );
        std::fs::write(&cc, "cc (stub) 14\n").unwrap();
        assert!(
            !t.stamp_file().exists(),
            "a stamp was left after the compilers changed (stamped {stamped})"
        );
        t.stamp();
    }
    // ⟨TLS-198⟩ A failed working-tree build in a stamped folder leaves no stamp
    // (it may have built part of the folder with other compilers; review r4, sol).
    assert!(
        t.stamp_file().exists(),
        "precondition: the folder is stamped"
    );
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let (code, text) = t.speed(
        &[
            ws.to_str().unwrap(),
            "--build-only",
            "--base-exe",
            base.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
        &cache("failed"),
        false,
        &[],
    );
    assert_ne!(code, Some(0), "{text}");
    assert!(
        !t.stamp_file().exists(),
        "a failed build left the stamp: {text}"
    );
    t.stamp();
    // ⟨TLS-198⟩ ci-steps' build folder stamped with other compilers (or not at
    // all): its release-fast folder is removed (cargo and cc-rs would keep the
    // old C library), and the stamp is written after the build. ⟨TLS-302⟩ That
    // clean rebuild's binary is kept (a seeded worktree's first run has no
    // stamp), and a landing-shaped run on the same tree then takes the head from
    // the cache: the stub cargo fails, so a build would exit non-zero.
    let stale = t.path("target/gate-release/release-fast/old.o");
    for (old, name) in [(None, "stamp-missing"), (Some("-rold\n"), "stamp-old")] {
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, "x").unwrap();
        match old {
            Some(s) => std::fs::write(t.stamp_file(), s).unwrap(),
            None => std::fs::remove_file(t.stamp_file()).unwrap(),
        }
        assert!(
            t.build_keeps(&cache(name), &[]),
            "the clean rebuild in a folder of other compilers kept no binary ({old:?})"
        );
        assert!(!stale.exists(), "release-fast was not cleaned ({old:?})");
        assert_eq!(
            std::fs::read_to_string(t.stamp_file()).unwrap(),
            format!("{}\n", t.rid()),
            "the stamp was not written ({old:?})"
        );
        let (code, text) = t.speed(
            &[
                ws.to_str().unwrap(),
                "--build-only",
                "--base-exe",
                base.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            &cache(name),
            false,
            &[],
        );
        assert_eq!(
            code,
            Some(0),
            "the landing-shaped run built ({old:?}): {text}"
        );
        assert!(
            text.contains(&format!("(key {}): no build", t.key())),
            "the landing-shaped run did not take the head from the cache ({old:?}): {text}"
        );
    }
    // ⟨TLS-308⟩ A release-fast that cannot be reset (its parent read-only: no
    // aside can be made) stops the run (exit 2): nothing is built, kept or
    // stamped, and no marker is left, so the next run resets it again. (TLS-302
    // built on in a folder it could not remove, keeping nothing.)
    std::fs::write(t.stamp_file(), "-rold\n").unwrap();
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, "x").unwrap();
    use std::os::unix::fs::PermissionsExt;
    let parent = t.path("target/gate-release");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (code, text) = t.speed(
        &[
            ws.to_str().unwrap(),
            "--build-only",
            "--base-exe",
            base.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
        &cache("unreset"),
        true,
        &[],
    );
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        code,
        Some(2),
        "a folder that could not be reset was built: {text}"
    );
    assert!(!text.contains("building the working tree"), "{text}");
    assert!(!cache("unreset").join("trees").exists(), "{text}");
    assert!(
        !t.path("target/gate-release/release-fast/.target-heal-boot")
            .exists(),
        "{text}"
    );
    // A clean run marks the folder again (the refused reset left no marker).
    assert!(t.build_keeps(&cache("remarked"), &[]), "a clean tree keeps");
    // ⟨TLS-302⟩ Compilers that cannot be run (`toolchain_id` None): nothing is
    // removed and nothing is kept.
    std::fs::write(t.stamp_file(), "-rold\n").unwrap();
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, "x").unwrap();
    let cc_txt = t.path("tools/cc.txt");
    std::fs::remove_file(&cc_txt).unwrap();
    assert!(
        !t.build_keeps(&cache("no-compilers"), &[]),
        "a build with compilers that cannot be run kept a binary"
    );
    assert!(
        stale.exists(),
        "release-fast was cleaned with no compilers read"
    );
    std::fs::write(&cc_txt, "cc (stub) 14\n").unwrap();
    t.stamp();
    // Clean again (stamped by the row above): keeps.
    assert!(
        t.build_keeps(&cache("again"), &[]),
        "a clean tree keeps again"
    );
}

/// TLS-34: `cdo-speed --warm REV` seeds REV's entry from a binary kept for
/// REV's tree and grammar and builds nothing (the stub cargo fails); ⟨TLS-357⟩
/// also after the grammar clone moved on (the commit names its grammar).
///
/// Mutations (2026-11-13): `cached_binary` without its seeding step -> the
/// first warm builds, the stub fails, the exit-code assert fails. (The key's
/// grammar part is pinned by `speed_json_names_each_sides_own_grammar`.)
#[cfg(target_os = "linux")]
#[test]
fn speed_warm_seeds_a_commit_from_its_trees_gate_binary() {
    let t = Throwaway::new();
    let cache = t.path("cache");
    assert!(
        t.build_keeps(&cache, &[]),
        "precondition: the gate kept its binary"
    );
    let head = t.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t.speed(&["--warm", &head], &cache, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("seeded from a gate's build"), "{text}");
    assert_eq!(std::fs::read(t.bin(&cache).join("alsem")).unwrap(), built());
    // ⟨TLS-379 r1, Opus⟩ The seeded alsem is kept by build inputs too: a tooling child's
    // warm builds nothing (the stub cargo fails).
    std::fs::create_dir_all(t.path("repo/scripts")).unwrap();
    std::fs::write(t.path("repo/scripts/tool2"), "t\n").unwrap();
    t.commit("repo");
    let child = t.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t.speed(&["--warm", &child], &cache, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!("alsem from {}'s build", &head[..10])),
        "{text}"
    );
    // ⟨TLS-357⟩ The grammar clone moved on: the commit still names its own grammar, so
    // the kept binary is still this build's (seeded, nothing built).
    let t2 = Throwaway::new();
    let cache2 = t2.path("cache");
    assert!(t2.build_keeps(&cache2, &[]));
    crate::grammar_commit(&t2.path("grammar"), "g2", "g2");
    let head2 = t2.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t2.speed(&["--warm", &head2], &cache2, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("seeded from a gate's build"), "{text}");
    // ⟨TLS-377 r2, sol⟩ A commit whose tree differs only in an inert path has the kept
    // binary's build key, but its own `bin/` entry is never seeded from another tree's build.
    let t3 = Throwaway::new();
    let cache3 = t3.path("cache");
    assert!(t3.build_keeps(&cache3, &[]));
    std::fs::write(t3.path("repo/CHANGELOG.md"), "- a line\n").unwrap();
    t3.commit("repo");
    let head3 = t3.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t3.speed(&["--warm", &head3], &cache3, false, &[]);
    assert!(
        !text.contains("seeded from a gate's build"),
        "another tree's build seeded the commit's own entry: {text}"
    );
    // Not seeded, so it built: the stub cargo fails (review r2, Opus: an early stop
    // would pass the line above too).
    assert_ne!(code, Some(0), "{text}");
    assert!(text.contains("building alsem (once per commit)"), "{text}");
}

/// ⟨TLS-379⟩ A base takes another commit's build of the same build inputs (grammar and
/// compilers): `--warm` (a base) of a tooling-only commit (docs, scripts, tests outside
/// tests/fixtures, top-level Markdown) builds nothing (the stub cargo fails) and names the
/// commit whose build it took. It is never published into the commit's own entry, so a
/// head of that commit (`cached_binary` without `by_inputs`) still builds. A change to a
/// build input misses: src, tests/fixtures, a new top-level folder, and an excluded file a
/// source names in `include_str!` (`build_reads`).
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls379/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_base_takes_a_build_of_the_same_build_inputs() {
    let t = Throwaway::new();
    let cache = t.path("cache");
    // A source that reads an excluded file at compile time.
    std::fs::create_dir_all(t.path("repo/src")).unwrap();
    std::fs::create_dir_all(t.path("repo/.github")).unwrap();
    std::fs::write(
        t.path("repo/src/inc.rs"),
        "pub const R: &str = include_str!(\"../.github/read.txt\");\n",
    )
    .unwrap();
    std::fs::write(t.path("repo/.github/read.txt"), "r1\n").unwrap();
    t.commit("repo");
    let first = t.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t.speed(&["--warm", &first], &cache, true, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("building alsem (once per commit)"), "{text}");

    // Tooling only: the first commit's build, nothing built.
    for (p, s) in [
        (".github/n.md", "n\n"),
        ("scripts/tool", "t\n"),
        ("tests/tooling/x.rs", "x\n"),
        ("NOTES.md", "m\n"),
    ] {
        std::fs::create_dir_all(t.path(&format!("repo/{p}")).parent().unwrap()).unwrap();
        std::fs::write(t.path(&format!("repo/{p}")), s).unwrap();
    }
    t.commit("repo");
    let tooling = t.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t.speed(&["--warm", &tooling], &cache, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!("alsem from {}'s build", &first[..10])),
        "{text}"
    );
    // Not in the commit's own entry: a head of it builds (the stub fails).
    assert!(!t.bin(&cache).join("alsem").exists(), "{text}");
    let (code, text) = t.cached_with_aldump(&cache, false, &[]);
    assert_ne!(
        code,
        Some(0),
        "a head never takes another commit's build: {text}"
    );

    // Each build input changed alone, from the tooling commit: a miss (it builds, and the
    // stub cargo fails).
    for (what, p, s) in [
        ("a source", "src/y.rs", "fn y() {}\n"),
        ("a fixture", "tests/fixtures/f.txt", "f\n"),
        ("a new top-level folder", "newdir/x", "x\n"),
        ("a file a source includes", ".github/read.txt", "r2\n"),
    ] {
        t.git("repo", &["checkout", "-q", "--detach", &tooling]);
        std::fs::create_dir_all(t.path(&format!("repo/{p}")).parent().unwrap()).unwrap();
        std::fs::write(t.path(&format!("repo/{p}")), s).unwrap();
        t.commit("repo");
        let rev = t.git("repo", &["rev-parse", "HEAD"]);
        let (code, text) = t.speed(&["--warm", &rev], &cache, false, &[]);
        assert_ne!(code, Some(0), "{what}: {text}");
        assert!(
            text.contains("building alsem (once per commit)"),
            "{what}: {text}"
        );
    }

    // ⟨r1⟩ A build that reads an excluded file: a commit `setup` makes (built, the stub
    // cargo passing), then a child changing only that file must build (no key, or a key
    // that keeps the file).
    let write = |p: &str, s: &str| {
        std::fs::create_dir_all(t.path(&format!("repo/{p}")).parent().unwrap()).unwrap();
        std::fs::write(t.path(&format!("repo/{p}")), s).unwrap();
    };
    let cases: [(&str, &dyn Fn(), &str); 14] = [
        (
            "an include joined by concat!",
            &|| {
                write(
                    "src/cat.rs",
                    "pub const C: &str = include_str!(concat!(\"../.git\", \"hub/c.txt\"));\n",
                );
                write(".github/c.txt", "c1\n");
            },
            ".github/c.txt",
        ),
        (
            "a build.rs path joined from pieces",
            &|| {
                write(
                    "build.rs",
                    "fn main() { let _ = std::fs::read(concat!(env!(\"CARGO_MANIFEST_DIR\"), \
                     \"/tests/da\", \"ta.txt\")); }\n",
                );
                write("tests/data.txt", "d1\n");
            },
            "tests/data.txt",
        ),
        (
            "a single-quoted TOML path",
            &|| write(".cargo/config.toml", "[env]\nW = 'scripts/tool'\n"),
            "scripts/tool",
        ),
        (
            "a tracked symlink",
            &|| {
                write(".github/s.txt", "s1\n");
                std::os::unix::fs::symlink("../.github/s.txt", t.path("repo/src/s.txt")).unwrap();
            },
            ".github/s.txt",
        ),
        (
            "a build.rs walking a folder",
            &|| {
                write(
                    "build.rs",
                    "fn main() { for _ in std::fs::read_dir(\".\").unwrap() {} }\n",
                )
            },
            ".github/n.md",
        ),
        // ⟨r1, Opus⟩ Reads the key follows: each keeps its file in the key.
        (
            "include_str! with brackets",
            &|| {
                write(
                    "src/br.rs",
                    "pub const B: &str = include_str![\"../.github/b.txt\"];\n",
                );
                write(".github/b.txt", "b1\n");
            },
            ".github/b.txt",
        ),
        (
            "a #[cfg_attr(.., path)]",
            &|| {
                write(
                    "src/ca.rs",
                    "#[cfg_attr(all(), path = \"../.github/m.rs\")]\nmod m;\n",
                );
                write(".github/m.rs", "pub fn m() {}\n");
            },
            ".github/m.rs",
        ),
        (
            "a #[path]",
            &|| {
                write("src/pa.rs", "#[path = \"../.github/p.rs\"]\nmod p;\n");
                write(".github/p.rs", "pub fn p() {}\n");
            },
            ".github/p.rs",
        ),
        (
            "a double-quoted Cargo.toml path",
            &|| {
                write(
                    "crates/k/Cargo.toml",
                    "[package]\nname = \"k\"\nbuild = \"../../scripts/tool\"\n",
                )
            },
            "scripts/tool",
        ),
        // ⟨r2, sol⟩
        (
            "an escape in an include path",
            &|| {
                write(
                    "src/es.rs",
                    "pub const E: &str = include_str!(\"../.git\\x68ub/e.txt\");\n",
                );
                write(".github/e.txt", "e1\n");
            },
            ".github/e.txt",
        ),
        (
            "a #[cfg_attr] over several lines",
            &|| {
                write(
                    "src/ml.rs",
                    "#[cfg_attr(\n    all(),\n    path = \"../.github/ml.rs\"\n)]\nmod ml;\n",
                );
                write(".github/ml.rs", "pub fn ml() {}\n");
            },
            ".github/ml.rs",
        ),
        // ⟨r2, Opus⟩
        (
            "a #[ at a line's end, its path on the next",
            &|| {
                write(
                    "src/nl.rs",
                    "#[\n    path = \"../.github/nl.rs\"\n]\nmod nl;\n",
                );
                write(".github/nl.rs", "pub fn nl() {}\n");
            },
            ".github/nl.rs",
        ),
        (
            "a spaced include_str !",
            &|| {
                write(
                    "src/sp.rs",
                    "pub const S: &str = include_str !(\"../.github/sp.txt\");\n",
                );
                write(".github/sp.txt", "s1\n");
            },
            ".github/sp.txt",
        ),
        (
            "an export-subst attribute",
            &|| {
                write(".gitattributes", "src/v.txt export-subst\n");
                write("src/v.txt", "$Format:%H$\n");
            },
            ".github/n.md",
        ),
    ];
    for (what, setup, read) in cases {
        t.git("repo", &["checkout", "-q", "--detach", &tooling]);
        setup();
        t.commit("repo");
        let rev = t.git("repo", &["rev-parse", "HEAD"]);
        let (code, text) = t.speed(&["--warm", &rev], &cache, true, &[]);
        assert_eq!(code, Some(0), "{what}, setup: {text}");
        write(read, "changed\n");
        t.commit("repo");
        let rev = t.git("repo", &["rev-parse", "HEAD"]);
        let (code, text) = t.speed(&["--warm", &rev], &cache, false, &[]);
        assert_ne!(code, Some(0), "{what}: {text}");
        assert!(
            text.contains("building alsem (once per commit)"),
            "{what}: {text}"
        );
    }

    // ⟨r2, Opus⟩ A path in a whole-line comment is no read: a Cargo.toml comment naming
    // tests/ (as benches/Cargo.toml's does) leaves a tests/tooling change reusing the build.
    t.git("repo", &["checkout", "-q", "--detach", &tooling]);
    write(
        "crates/c/Cargo.toml",
        "# includes \"../../tests/perf/x.rs\" resolve as before\n[package]\nname = \"c\"\n",
    );
    t.commit("repo");
    let commented = t.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t.speed(&["--warm", &commented], &cache, true, &[]);
    assert_eq!(code, Some(0), "setup: {text}");
    write("tests/tooling/x.rs", "changed\n");
    t.commit("repo");
    let rev = t.git("repo", &["rev-parse", "HEAD"]);
    let (code, text) = t.speed(&["--warm", &rev], &cache, false, &[]);
    assert_eq!(
        code,
        Some(0),
        "a commented path kept tests/ in the key: {text}"
    );
    assert!(
        text.contains(&format!("alsem from {}'s build", &commented[..10])),
        "{text}"
    );

    // ⟨r1, sol⟩ An entry whose `.commit` names other bytes is no seed: the tooling commit
    // builds again once every entry's line names a wrong digest.
    let inputs = cache.join("inputs");
    let mut named = 0;
    for dir in std::fs::read_dir(&inputs).unwrap() {
        let line = dir.unwrap().path().join("alsem.commit");
        if let Ok(s) = std::fs::read_to_string(&line) {
            let origin = s.split_whitespace().next().unwrap().to_string();
            std::fs::write(&line, format!("{origin} {}\n", "0".repeat(64))).unwrap();
            named += 1;
        }
    }
    assert!(
        named >= 1,
        "precondition: the inputs entries exist in {inputs:?}"
    );
    let (code, text) = t.speed(&["--warm", &tooling], &cache, false, &[]);
    assert_ne!(code, Some(0), "a mislabelled entry seeded: {text}");
    assert!(text.contains("building alsem (once per commit)"), "{text}");
}

/// ⟨TLS-308⟩ Write the digest a cache entry is published with (`<entry>.sha256`),
/// for an entry a test wrote by hand.
#[cfg(target_os = "linux")]
fn keep_digest(entry: &std::path::Path) {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(std::fs::read(entry).unwrap());
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    let mut name = entry.as_os_str().to_owned();
    name.push(".sha256");
    std::fs::write(name, format!("{hex}\n")).unwrap();
}

/// ⟨TLS-308⟩ Write an executable ELF stub that runs `script` at `path` (the shape
/// cdo-speed's cache holds).
#[cfg(target_os = "linux")]
fn write_elf(path: &std::path::Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, crate::elf_stub::stub(script)).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// TLS-293: the working tree's head takes the binary a run kept for its exact
/// key (`trees/<key>/alsem`) and builds nothing; another key, or no key (a
/// dirty tree, an assume-unchanged or skip-worktree entry), builds. The stub
/// cargo fails here after the first build, so a run that builds exits
/// non-zero. `--build-only` leaves `head-cached.json`; the `--no-build` run after
/// it, run as cdo-gate runs it (`--no-build --out X --run-token T`, timing a stub
/// base), executes exactly the kept bytes, and refuses (exit 2) a swapped copy, a
/// damaged record, a moved tree, an `--out` with no record, or a record of
/// another run's token (review r1, sol and Fable). The kept binary and the stub
/// cargo's build have distinct bytes; the kept one is a script that says it ran.
/// ⟨TLS-308⟩ A kept entry is used only with its digest (`<entry>.sha256`): one
/// whose digest no longer matches (an old digest left beside a replaced binary)
/// is a miss, removed and rebuilt. `--no-build` never reads gate-release: a built
/// head is recorded too (source `built`), with this run's token.
///
/// Discrimination proofs: /work/.al-sem/tools-notes/tls293/proofs.md,
/// /work/.al-sem/tools-notes/tls308/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_head_reuses_the_binary_kept_for_its_key() {
    use std::os::unix::fs::PermissionsExt;
    let t = Throwaway::new();
    let cache = t.path("cache");
    let (ws, base, out, other) = (
        t.path("ws"),
        t.path("base-alsem"),
        t.path("out"),
        t.path("out-other"),
    );
    let head_build = |more: &[&str]| {
        let mut args = vec![
            ws.to_str().unwrap(),
            "--build-only",
            "--base-exe",
            base.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--run-token",
            "tok",
        ];
        args.extend_from_slice(more);
        t.speed(&args, &cache, false, &[])
    };
    assert!(
        t.build_keeps(&cache, &[]),
        "precondition: a run kept its binary"
    );
    let kept = cache.join("trees").join(t.key()).join("alsem");
    let which = t.path("which");
    let script = |name: &str| format!("#!/bin/sh\necho {name} >> '{}'\nexit 1\n", which.display());
    // ⟨TLS-308⟩ A binary replaced under its old digest: a miss, removed, built.
    write_elf(&kept, &script("kept"));
    let (code, text) = head_build(&[]);
    assert_ne!(
        code,
        Some(0),
        "a binary with another's digest was used: {text}"
    );
    assert!(text.contains("removed (a miss"), "{text}");
    assert!(text.contains("building the working tree"), "{text}");
    assert!(!kept.exists(), "the bad entry was kept: {text}");
    // ⟨r1, item 7⟩ Shape: a shell script under its own digest (no ELF file) is a
    // miss, and so is a non-executable ELF entry (the reader never chmods a source
    // into shape). Proof (Edit, reverted; proofs.md): take_cached's
    // `cache_shaped(entry)` check removed -> red at the second case (the copy is
    // made executable, so only the source check sees it).
    for (what, elf, mode) in [("a script", false, 0o755), ("not executable", true, 0o644)] {
        if elf {
            write_elf(&kept, &script("kept"));
        } else {
            std::fs::write(&kept, script("kept")).unwrap();
        }
        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(mode)).unwrap();
        keep_digest(&kept);
        let (code, text) = head_build(&[]);
        assert_ne!(code, Some(0), "{what} was used: {text}");
        assert!(text.contains("removed (a miss"), "{what}: {text}");
        assert!(!kept.exists(), "{what} was kept: {text}");
    }
    // An interrupted replacement (publish_cached removes the digest first): an ELF
    // entry with no digest is a miss.
    write_elf(&kept, &script("kept"));
    let (code, text) = head_build(&[]);
    assert_ne!(code, Some(0), "an entry with no digest was used: {text}");
    assert!(text.contains("no digest"), "{text}");
    assert!(!kept.exists(), "{text}");
    write_elf(&kept, &script("kept"));
    keep_digest(&kept);
    // The base: a stub server, so the head's server is started after it.
    let timed_env = t.timed_env();
    let timed_env: Vec<(&str, &str)> = timed_env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    // `--no-build --out <dir>`, as cdo-gate's speed phase runs it; `base` names
    // the base server (the stub, or a wrapper around it).
    let no_build_with = |dir: &std::path::Path, stub: &std::path::Path| {
        t.speed(
            &[
                ws.to_str().unwrap(),
                "--no-build",
                "--base-exe",
                stub.to_str().unwrap(),
                "--rounds",
                "1",
                "--warm-samples",
                "1",
                "--out",
                dir.to_str().unwrap(),
                "--run-token",
                "tok",
            ],
            &cache,
            false,
            &timed_env,
        )
    };
    let no_build = |dir: &std::path::Path| no_build_with(dir, &t.path("stub-base"));
    let marker = out.join("head-cached.json");
    // 1. The same key: no build (the failing cargo is never run).
    let (code, text) = head_build(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!(
            "from the cache, {} (key {}): no build",
            kept.display(),
            t.key()
        )),
        "{text}"
    );
    assert!(!text.contains("building the working tree"), "{text}");
    assert_eq!(
        std::fs::read(out.join("head-alsem")).unwrap(),
        crate::elf_stub::stub(&script("kept"))
    );
    assert!(marker.exists(), "{text}");
    // The `--no-build` run after it executes exactly the kept bytes.
    let (_, text) = no_build(&out);
    assert!(
        text.contains(&format!(
            "head binary: cache, {}/.head-timed-",
            out.display()
        )) && text.contains(&format!("(key {})", t.key())),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(&which).unwrap_or_default(),
        "kept\n",
        "the timed head was not the kept binary: {text}"
    );
    // A swap of head-alsem AFTER the check (the base server, started after it,
    // swaps it; review r2, sol): the checked private copy is still what runs.
    write_elf(&t.path("swapped-alsem"), &script("swapped"));
    std::fs::write(
        t.path("swapping-base"),
        format!(
            "#!/bin/sh\ncp '{}' '{}'\nexec '{}' \"$@\"\n",
            t.path("swapped-alsem").display(),
            out.join("head-alsem").display(),
            t.path("stub-base").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        t.path("swapping-base"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let (_, text) = no_build_with(&out, &t.path("swapping-base"));
    assert_eq!(
        std::fs::read(out.join("head-alsem")).unwrap(),
        crate::elf_stub::stub(&script("swapped")),
        "precondition: the base swapped head-alsem: {text}"
    );
    assert_eq!(
        std::fs::read_to_string(&which).unwrap_or_default(),
        "kept\nkept\n",
        "a head-alsem swapped after the check was timed: {text}"
    );
    // A swapped copy in `--out`: refused.
    std::fs::write(out.join("head-alsem"), script("swapped")).unwrap();
    let (code, text) = no_build(&out);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("sha256 differs"), "{text}");
    // A damaged marker: refused with exit 2, not a traceback's 1.
    assert_eq!(head_build(&[]).0, Some(0));
    std::fs::write(&marker, "{").unwrap();
    let (code, text) = no_build(&out);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("cannot be read"), "{text}");
    // A marker whose key is null, on a tree with no key (review r2, sol): `None ==
    // None` must not pass.
    assert_eq!(head_build(&[]).0, Some(0));
    let mut m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&marker).unwrap()).unwrap();
    m["key"] = serde_json::Value::Null;
    std::fs::write(&marker, m.to_string()).unwrap();
    std::fs::write(t.path("repo/new.txt"), "x\n").unwrap();
    let (code, text) = no_build(&out);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("has no build key"), "{text}");
    std::fs::remove_file(t.path("repo/new.txt")).unwrap();
    // Another `--out` (no record there): refused, never gate-release's binary.
    assert_eq!(head_build(&[]).0, Some(0));
    let (code, text) = no_build(&other);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("cannot be read"), "{text}");
    // ⟨TLS-308⟩ A record another run left in a reused `--out` (its token).
    let (code, text) = t.speed(
        &[
            ws.to_str().unwrap(),
            "--no-build",
            "--base-exe",
            t.path("stub-base").to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--run-token",
            "another",
        ],
        &cache,
        false,
        &timed_env,
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("left by another run"), "{text}");
    // The tree moved since the `--build-only`: a dirty tree has no key; a new
    // commit has another key.
    std::fs::write(t.path("repo/a.txt"), "two\n").unwrap();
    let (code, text) = no_build(&out);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("has no build key"), "{text}");
    t.commit("repo");
    let (code, text) = no_build(&out);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("changed since --build-only"), "{text}");
    // Back to the kept tree (a throwaway repo).
    t.git("repo", &["reset", "-q", "--hard", "HEAD~1"]);
    assert_eq!(
        std::fs::read_to_string(&which).unwrap_or_default(),
        "kept\nkept\n",
        "a refused run executed a head: {text}"
    );
    // 3. No key: an untracked file, on the very tree whose binary is kept. The
    // marker of the hit before is removed first (an earlier run's).
    assert!(marker.exists(), "precondition: a marker from the hit");
    std::fs::write(t.path("repo/new.txt"), "x\n").unwrap();
    let (code, text) = head_build(&[]);
    assert_ne!(code, Some(0), "a dirty tree took the cached binary: {text}");
    assert!(text.contains("building the working tree"), "{text}");
    assert!(
        !marker.exists(),
        "a stale head-cached.json was left: {text}"
    );
    std::fs::remove_file(t.path("repo/new.txt")).unwrap();
    // No key: an assume-unchanged or a skip-worktree entry hides an edit from
    // `git status`, in the repo (review r1, sol): neither reused nor kept.
    // ⟨TLS-357⟩ In the grammar clone (review r2, sol) it is no input any more: the
    // build reads a snapshot of the commit the tree names, so the binary is reused.
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        t.git("grammar", &["update-index", flag, "a.txt"]);
        std::fs::write(t.path("grammar/a.txt"), "hidden\n").unwrap();
        let (code, text) = head_build(&[]);
        assert_eq!(code, Some(0), "grammar {flag}: {text}");
        assert!(text.contains("): no build"), "grammar {flag}: {text}");
        let undo = flag.replace("--", "--no-");
        t.git("grammar", &["update-index", &undo, "a.txt"]);
        t.git("grammar", &["checkout", "-q", "--", "a.txt"]);
    }
    for (clone, flag) in [("repo", "--assume-unchanged"), ("repo", "--skip-worktree")] {
        t.git(clone, &["update-index", flag, "a.txt"]);
        std::fs::write(t.path(&format!("{clone}/a.txt")), "hidden\n").unwrap();
        assert_eq!(
            t.git(clone, &["status", "--porcelain"]),
            "",
            "precondition: {flag} hides the edit in {clone}"
        );
        let (code, text) = head_build(&[]);
        assert_ne!(
            code,
            Some(0),
            "{clone} {flag}: took the cached binary: {text}"
        );
        assert!(text.contains("building the working tree"), "{text}");
        let fresh = t.path(&format!("cache-{clone}{flag}"));
        t.stamp();
        assert!(!t.build_keeps(&fresh, &[]), "{clone} {flag}: kept a binary");
        let undo = flag.replace("--", "--no-");
        t.git(clone, &["update-index", &undo, "a.txt"]);
        t.git(clone, &["checkout", "-q", "--", "a.txt"]);
    }
    // Another key (a new commit) builds; a failed build leaves no record and no
    // head (⟨TLS-308⟩ `--build-only` drops both first: a killed one too).
    assert_eq!(head_build(&[]).0, Some(0));
    assert!(marker.exists(), "precondition: a hit leaves a record");
    std::fs::write(t.path("repo/a.txt"), "next\n").unwrap();
    t.commit("repo");
    let (code, text) = head_build(&[]);
    assert_ne!(code, Some(0), "another key took the cached binary: {text}");
    assert!(text.contains("building the working tree"), "{text}");
    assert!(
        !marker.exists() && !out.join("head-alsem").exists(),
        "{text}"
    );
    let (code, text) = no_build(&out);
    assert_eq!(code, Some(2), "a failed build's --out was timed: {text}");
    assert!(
        kept.exists(),
        "precondition: the old key's binary is still kept"
    );
    // A successful build records its head with this run's token: the `--no-build`
    // times exactly the bytes built (the stub cargo's), from the record.
    let (code, text) = t.speed(
        &[
            ws.to_str().unwrap(),
            "--build-only",
            "--base-exe",
            base.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--run-token",
            "tok",
        ],
        &cache,
        true,
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let rec: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&marker).unwrap()).unwrap();
    assert_eq!(rec["source"], "built", "{rec}");
    assert_eq!(rec["token"], "tok", "{rec}");
    let (_, text) = no_build(&out);
    assert!(text.contains("head binary: built, "), "{text}");
}

/// ⟨TLS-377⟩ The head's build key leaves out exactly the inert paths (`CHANGELOG.md`,
/// Markdown under `docs/`), so a lane's kept head binary serves its CHANGELOG commit and
/// land's merge of it, and says so: `head: reused kept binary <key> built from <tree>` in
/// the log, `built_from` in the `--build-only` record. (T1, T4) An inert-only commit keeps
/// the key and builds nothing. (T2) A source file, Markdown under `tests/` and a `docs/`
/// file that is no Markdown each move the key, and the head builds (the stub cargo fails
/// here, so a build exits non-zero). (T5) A landing merge of a master that moved product
/// code has another key and builds; one whose master moved only inert paths reuses.
///
/// Discrimination proofs: /work/.al-sem/tools-notes/tls377/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_head_key_leaves_out_only_inert_paths() {
    let t = Throwaway::new();
    let cache = t.path("cache");
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let head_build = || {
        t.speed(
            &[
                ws.to_str().unwrap(),
                "--build-only",
                "--base-exe",
                base.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--run-token",
                "tok",
            ],
            &cache,
            false,
            &[],
        )
    };
    let write = |rel: &str, text: &str| {
        let p = t.path(&format!("repo/{rel}"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    let reused = |k: &str, tree: &str| format!("head: reused kept binary {k} built from {tree}");
    assert!(
        t.build_keeps(&cache, &[]),
        "precondition: a run kept its binary"
    );
    let (k0, tree0) = (t.key(), t.git("repo", &["rev-parse", "HEAD^{tree}"]));
    assert!(
        cache.join("trees").join(&k0).join("alsem").exists(),
        "precondition: kept under the build-tree key {k0}"
    );
    // T1, T4: CHANGELOG.md and a docs Markdown file change; the key and the binary stay.
    write("CHANGELOG.md", "## [Unreleased]\n- a line\n");
    write("docs/notes/a.md", "prose\n");
    t.commit("repo");
    assert_ne!(t.git("repo", &["rev-parse", "HEAD^{tree}"]), tree0);
    assert_eq!(t.key(), k0, "an inert-only commit moved the key");
    let (code, text) = head_build();
    assert_eq!(code, Some(0), "an inert-only commit built: {text}");
    assert!(text.contains(&reused(&k0, &tree0)), "{text}");
    let rec: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("head-cached.json")).unwrap())
            .unwrap();
    assert_eq!(rec["built_from"], tree0.as_str(), "{rec}");
    // T2: every other path moves the key; the head builds. Removed again, the key is back.
    for (rel, what) in [
        ("src/x.rs", "a source file"),
        ("tests/x.md", "Markdown under tests/"),
        ("docs/x.rs", "a docs/ file that is no Markdown"),
    ] {
        write(rel, "x\n");
        t.commit("repo");
        assert_ne!(t.key(), k0, "{what} kept the key");
        let (code, text) = head_build();
        assert_ne!(code, Some(0), "{what} reused the kept binary: {text}");
        assert!(text.contains("building the working tree"), "{what}: {text}");
        t.git("repo", &["rm", "-q", rel]);
        t.commit("repo");
        assert_eq!(t.key(), k0, "{what}: the key did not come back");
    }
    // T5: land merges the lane branch into a master that moved.
    let main = t.git("repo", &["rev-parse", "--abbrev-ref", "HEAD"]);
    t.git("repo", &["checkout", "-q", "-b", "lane"]);
    write(
        "CHANGELOG.md",
        "## [Unreleased]\n- a line\n- the lane's numbers\n",
    );
    t.commit("repo");
    assert_eq!(
        t.key(),
        k0,
        "precondition: the lane's CHANGELOG commit keeps the key"
    );
    let land = |master_rel: &str| {
        t.git("repo", &["checkout", "-q", &main]);
        t.git(
            "repo",
            &[
                "checkout",
                "-q",
                "-b",
                &format!("m-{}", master_rel.replace('/', "-")),
            ],
        );
        write(master_rel, "master moved\n");
        t.commit("repo");
        t.git("repo", &["merge", "-q", "--no-edit", "lane"]);
        let key = t.key();
        let (code, text) = head_build();
        t.git("repo", &["checkout", "-q", "lane"]);
        (key, code, text)
    };
    let (key, code, text) = land("src/moved.rs");
    assert_ne!(key, k0, "a master move with product code kept the key");
    assert_ne!(
        code,
        Some(0),
        "a landing over moved product code reused: {text}"
    );
    assert!(text.contains("building the working tree"), "{text}");
    let (key, code, text) = land("docs/moved.md");
    assert_eq!(key, k0, "a master move of only inert paths moved the key");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(&reused(&k0, &tree0)), "{text}");
    // T6 (review r1, sol and Opus): a tree that tracks any symlink has nothing inert (a build
    // reading through one could reach an inert file, by a path link text cannot show): a
    // docs edit rebuilds, whether the link names it or not. (T1 is the control: no symlink.)
    t.git("repo", &["checkout", "-q", &main]);
    let link = |at: &str, to: &str| {
        let p = t.path(&format!("repo/{at}"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, p).unwrap();
    };
    for (at, to) in [
        ("src/tuning.txt", "../docs/t.md"),
        ("src/alias.rs", "lib.rs"),
    ] {
        t.git(
            "repo",
            &[
                "checkout",
                "-q",
                "-b",
                &format!("l-{}", at.replace('/', "-")),
            ],
        );
        write("docs/t.md", "one\n");
        link(at, to);
        t.commit("repo");
        assert!(t.build_keeps(&cache, &[]), "{at}: precondition: kept");
        write("docs/t.md", "two\n");
        t.commit("repo");
        let (code, text) = head_build();
        assert_ne!(
            code,
            Some(0),
            "{at} -> {to}: a docs edit beside a symlink reused: {text}"
        );
        assert!(text.contains("building the working tree"), "{text}");
        t.git("repo", &["checkout", "-q", &main]);
    }
    // T7 (review r1, Opus): only a plain file is inert. A submodule entry at an inert path
    // stays in the key: moving it to another commit rebuilds.
    t.git("repo", &["checkout", "-q", "-b", "gitlink"]);
    let (c1, c2) = (
        t.git("repo", &["rev-parse", "HEAD"]),
        t.git("repo", &["rev-parse", "HEAD~1"]),
    );
    let gitlink = |c: &str| {
        t.git(
            "repo",
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{c},docs/sub.md"),
            ],
        );
        t.git("repo", &["commit", "-q", "-m", "gitlink"]);
    };
    // An unfilled submodule is an empty folder; without it git reports the entry deleted.
    std::fs::create_dir_all(t.path("repo/docs/sub.md")).unwrap();
    gitlink(&c1);
    assert_eq!(
        t.git("repo", &["status", "--porcelain"]),
        "",
        "gitlink: precondition: clean"
    );
    assert!(t.build_keeps(&cache, &[]), "gitlink: precondition: kept");
    gitlink(&c2);
    assert_eq!(
        t.git("repo", &["status", "--porcelain"]),
        "",
        "gitlink: precondition: clean"
    );
    let (code, text) = head_build();
    assert_ne!(
        code,
        Some(0),
        "a moved submodule at docs/sub.md reused: {text}"
    );
    assert!(text.contains("building the working tree"), "{text}");
}

/// ⟨TLS-377⟩ cdo-speed's inert set is gate-inert's: the paths the build key leaves out are
/// the ones gate-inert keeps every Rust source from reading.
#[test]
fn speed_inert_paths_are_gate_inerts() {
    let read = |f: &str| {
        std::fs::read_to_string(format!("{}/scripts/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    };
    let value = |text: &str, name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{name} = ")))
            .unwrap_or_else(|| panic!("no {name}"))
            .trim()
            .to_string()
    };
    let (speed, inert) = (read("cdo-speed"), read("gate-inert"));
    assert_eq!(
        value(&speed, "INERT_EXACT"),
        value(&inert, "GATE_INERT_EXACT")
    );
    assert_eq!(value(&speed, "INERT_DIR"), value(&inert, "GATE_INERT_DIR"));
}

/// ⟨TLS-323⟩ speed.json's `grammar`, which cdo-gate puts into the proof of a speed PASS:
/// ⟨TLS-357⟩ the head's grammar, and `grammars` {base, head}, each the commit that side's own
/// tree names, both null
/// when a side was built from more than its commit, that grammar and the compilers. Run as
/// cdo-gate runs it (`--build-only`, then `--no-build`), from a linked worktree, so a Cargo
/// config above it reaches the head's build only. ⟨TLS-357⟩ A base and a head on two grammars
/// (another node-types.json) both build, each from the snapshot of its own grammar commit,
/// keyed by it, and are timed (TLS-357 rows 1 and 5); the grammar clone's own state and
/// HEAD play no part.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls323/proofs.md,
/// /work/.al-sem/tools-notes/tls357/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_json_names_each_sides_own_grammar() {
    let t = Throwaway::new();
    let timed = t.timed_env();
    // The stub cargo "builds" a server; with EDIT it changes that file meanwhile.
    write_elf(
        &t.path("server"),
        &format!("exec '{}' \"$@\"\n", t.path("stub-base").display()),
    );
    let cargo = format!(
        "#!/bin/sh\n{CARGO_V}[ \"$1\" = metadata ] && exit 0\n[ -z \"$EDIT\" ] || echo edit >> \"$EDIT\"\n[ -z \"$SEEN\" ] || echo \"$TREE_SITTER_AL_PATH\" >> \"$SEEN\"\nmkdir -p \"$CARGO_TARGET_DIR/release-fast\" && cp '{}' \"$CARGO_TARGET_DIR/release-fast/alsem\"\n",
        t.path("server").display()
    );
    std::fs::write(t.path("bin-ok/cargo"), cargo).unwrap();

    std::fs::write(t.path("repo/.gitignore"), "/tree-sitter-al/\n").unwrap();
    t.commit("repo");
    let base = t.git("repo", &["rev-parse", "HEAD"]);
    let abs = |rel: &str| t.path(rel).to_str().unwrap().to_owned();
    t.git(
        "repo",
        &["worktree", "add", "-q", "--detach", &abs("lane/wt")],
    );
    for clone in ["repo/tree-sitter-al", "lane/wt/tree-sitter-al"] {
        t.git("grammar", &["clone", "-q", ".", &abs(clone)]);
    }
    let shared = t.git("grammar", &["rev-parse", "HEAD"]);

    let (cache, out) = (t.path("cache"), t.path("out"));
    // `between` runs after the build and before the timing.
    let grammar = |what: &str, env: &[(&str, &str)], between: &dyn Fn()| {
        let _ = std::fs::remove_dir_all(&out);
        let mut all: Vec<(&str, &str)> = timed.iter().map(|(k, v)| (*k, v.as_str())).collect();
        // No report children: nothing here would reap them.
        all.push(("STUB_IR_NO_REPORT", "1"));
        all.extend_from_slice(env);
        let run = |mode: &str| {
            let mut cmd = Throwaway::python3();
            cmd.arg(t.path("lane/wt/scripts/cdo-speed"))
                .arg(t.path("ws"))
                .args([mode, "--base", &base, "--run-token", "tok", "--rounds", "1"])
                .args(["--max-rounds", "1", "--warm-samples", "1", "--out"])
                .arg(&out);
            t.run(cmd, &cache, true, &all)
        };
        let (code, text) = run("--build-only");
        assert_eq!(code, Some(0), "{what}: {text}");
        between();
        let (_, text) = run("--no-build");
        let json = std::fs::read_to_string(out.join("speed.json")).unwrap_or_default();
        let json: serde_json::Value =
            serde_json::from_str(&json).unwrap_or_else(|e| panic!("{what}: {e}: {text}"));
        let field = |k: &str| {
            json.get(k)
                .unwrap_or_else(|| panic!("{what}: no {k} in {json}: {text}"))
                .clone()
        };
        // ⟨TLS-361⟩ Only `grammars` (both sides); the old one-sha `grammar` is gone.
        assert!(json.get("grammar").is_none(), "{what}: {json}");
        field("grammars")
    };
    let nothing = || ();
    let null = serde_json::Value::Null;
    let pair = |b: &str, h: &str| serde_json::json!({"base": b, "head": h});
    let one = pair(&shared, &shared);
    assert_eq!(grammar("one clone", &[], &nothing), one);
    // ⟨TLS-357⟩ This tree's cdo-gate writes its proof from this speed.json's `grammars`
    // (`<base's>/<head's>`): its own record_speed_passed, run as it is in the file.
    let json = std::fs::read_to_string(out.join("speed.json")).unwrap();
    let proof = gate_proof_from(&json, &t.path("proof"));
    assert!(
        proof.ends_with(&format!(" grammar={shared}/{shared}\n")),
        "this tree's cdo-gate wrote no proof from this speed.json: {proof:?}"
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&json).unwrap()["base_binary_from"],
        null,
        "a base built from its own commit"
    );

    // ⟨TLS-379⟩ A tooling-only commit as the base: it takes the first base's build (the same
    // build inputs), builds nothing, and speed.json and the line before the verdict name
    // the commit whose build it is. Its own `bin/` entry stays empty (a head of it builds).
    std::fs::create_dir_all(t.path("repo/.github")).unwrap();
    std::fs::write(t.path("repo/.github/n.md"), "n\n").unwrap();
    t.commit("repo");
    let docs = t.git("repo", &["rev-parse", "HEAD"]);
    let _ = std::fs::remove_dir_all(&out);
    let mut all: Vec<(&str, &str)> = timed.iter().map(|(k, v)| (*k, v.as_str())).collect();
    all.push(("STUB_IR_NO_REPORT", "1"));
    let seeded = |mode: &str| {
        let mut cmd = Throwaway::python3();
        cmd.arg(t.path("lane/wt/scripts/cdo-speed"))
            .arg(t.path("ws"))
            .args([mode, "--base", &docs, "--run-token", "tok", "--rounds", "1"])
            .args(["--max-rounds", "1", "--warm-samples", "1", "--out"])
            .arg(&out);
        t.run(cmd, &cache, true, &all)
    };
    let (code, text) = seeded("--build-only");
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!("alsem from {}'s build", &base[..10])),
        "{text}"
    );
    let (_, text) = seeded("--no-build");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("speed.json")).unwrap()).unwrap();
    assert_eq!(json["base_binary_from"], base.as_str(), "{text}");
    assert!(
        text.contains(&format!("base binary: {}'s build", &base[..10])),
        "{text}"
    );
    assert!(
        !listing(&cache.join("bin"))
            .iter()
            .any(|n| n.starts_with(&docs)),
        "{text}"
    );
    // ⟨r1, Opus⟩ The same commit as `--head` builds (the stub cargo fails): main's head
    // call never takes a build by build inputs.
    let _ = std::fs::remove_dir_all(&out);
    let mut cmd = Throwaway::python3();
    cmd.arg(t.path("lane/wt/scripts/cdo-speed"))
        .arg(t.path("ws"))
        .args(["--build-only", "--base", &base, "--head", &docs])
        .args(["--run-token", "tok", "--rounds", "1", "--out"])
        .arg(&out);
    let (code, text) = t.run(cmd, &cache, false, &all);
    assert_ne!(code, Some(0), "a head took another commit's build: {text}");
    assert!(
        text.contains(&format!("{}: building alsem", &docs[..10])),
        "{text}"
    );

    // ⟨TLS-357⟩ An edit git does not show, in the grammar clone: no build reads the clone's
    // files (TLS-323 had null here, when the head's build read the live clone).
    t.git("grammar", &["update-index", "--assume-unchanged", "a.txt"]);
    std::fs::write(t.path("grammar/a.txt"), "hidden\n").unwrap();
    assert_eq!(grammar("a hidden edit", &[], &nothing), one);
    t.git(
        "grammar",
        &["update-index", "--no-assume-unchanged", "a.txt"],
    );
    t.git("grammar", &["checkout", "-q", "--", "a.txt"]);

    std::fs::create_dir_all(t.path("lane/.cargo")).unwrap();
    std::fs::write(
        t.path("lane/.cargo/config.toml"),
        "[profile.release-fast]\n",
    )
    .unwrap();
    assert_eq!(grammar("a config above the worktree", &[], &nothing), null);
    std::fs::remove_dir_all(t.path("lane/.cargo")).unwrap();

    // A file added to the head's tree during its build (a new commit: nothing is cached) and
    // gone after it. The grammar clone is clean all along: only the key read again sees it.
    std::fs::write(t.path("lane/wt/a.txt"), "two\n").unwrap();
    t.commit("lane/wt");
    let edit = abs("lane/wt/stray");
    let put_back = || std::fs::remove_file(&edit).unwrap();
    let edited = grammar("edited during the build", &[("EDIT", &edit)], &put_back);
    assert_eq!(edited, null);

    // Without TREE_SITTER_AL_PATH both sides read the main checkout's clone (⟨TLS-357⟩ the
    // worktree's own clone, moved on here, is not read).
    let own = [("TREE_SITTER_AL_PATH", "")];
    crate::grammar_commit(&t.path("lane/wt/tree-sitter-al"), "moved", "moved");
    assert_eq!(grammar("the main clone", &own, &nothing), one);

    // ⟨TLS-357⟩ Two grammars: the head restamped to g2 (another node-types.json), the base
    // still naming g1. Both build, each from the snapshot of its own grammar commit and keyed
    // by it, and are timed.
    let g2 = crate::grammar_commit(&t.path("grammar"), "g2", "g2");
    crate::stamp_grammar(&t.path("lane/wt"), &g2[..8], "g2");
    t.commit("lane/wt");
    let seen = t.path("seen-two");
    let both = grammar(
        "two grammars",
        &[("SEEN", seen.to_str().unwrap())],
        &nothing,
    );
    assert_eq!(both, pair(&shared, &g2));
    let json = std::fs::read_to_string(out.join("speed.json")).unwrap();
    let proof = gate_proof_from(&json, &t.path("proof2"));
    assert!(
        proof.ends_with(&format!(" grammar={shared}/{g2}\n")),
        "{proof:?}"
    );
    let snap = |g: &str| cache.join("grammar").join(g);
    // The base was built (and cached) by the rows above, from g1's snapshot; the head now
    // from g2's.
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        format!("{}\n", snap(&g2).display())
    );
    for (g, types) in [(&shared, "g1"), (&g2, "g2")] {
        assert_eq!(
            std::fs::read_to_string(snap(g).join("src/node-types.json")).unwrap(),
            crate::node_types(types)
        );
        // ⟨TLS-512⟩ The export says which commit it is: the build has no git to ask there.
        assert_eq!(
            std::fs::read_to_string(snap(g).join("tree-sitter-al.commit")).unwrap(),
            format!("{g}\n")
        );
    }
    // Row 5: the keys name each side's own grammar.
    let names = |dir: &str| listing(&cache.join(dir));
    // ⟨TLS-377⟩ A kept head is named by its build tree, not its git tree.
    let (rid, tree) = (t.rid(), t.build_tree_id_of("lane/wt"));
    assert!(
        names("bin").contains(&format!("{base}-g{}{rid}", &shared[..12])),
        "{:?}",
        names("bin")
    );
    assert!(
        names("trees").contains(&format!("{tree}-g{}{rid}", &g2[..12])),
        "{:?}",
        names("trees")
    );
}

/// ⟨TLS-357⟩ A revision's grammar is derived from its own tree and checked, never guessed
/// (`revision_grammar`, asked here through `--revision-grammar`): exactly one
/// CACHE_VERSION_GRAMMAR stamp naming a commit, that commit found exactly once in the
/// grammar clone's objects, and its `src/node-types.json` hashing to the sidecar. Each
/// refusal (exit 2) names the side, the commit or hash, and what to do (rows 2-4 and the
/// ambiguous short hash). A real run refuses before it builds: `--warm` of such a commit, and
/// a working tree that names no commit.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls357/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_refuses_a_grammar_it_cannot_derive() {
    use sha2::{Digest, Sha256};
    let t = Throwaway::new();
    let cache = t.path("cache");
    let repo = t.path("repo");
    let grammar_of = |rev: &str| {
        t.speed(
            &["--revision-grammar", repo.to_str().unwrap(), rev],
            &cache,
            true,
            &[],
        )
    };
    let g1 = t.git("grammar", &["rev-parse", "HEAD"]);
    assert_eq!(grammar_of("HEAD"), (Some(0), format!("{g1}\n")));
    // ⟨TLS-357, Fable F5⟩ A grammar path that is no git folder says so.
    std::fs::create_dir_all(t.path("not-git")).unwrap();
    let not_git = t.path("not-git").display().to_string();
    let (code, text) = t.speed(
        &["--revision-grammar", repo.to_str().unwrap(), "HEAD"],
        &cache,
        true,
        &[("TREE_SITTER_AL_PATH", not_git.as_str())],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains(&format!("the grammar clone {not_git} is not a git folder")),
        "{text}"
    );
    // ⟨TLS-357, sol #2⟩ A kept snapshot is checked on every use: one whose node-types are
    // not its commit's, or a link (to a folder that holds the right ones), is refused
    // before any build.
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let build_with = |cache: &std::path::Path| {
        t.speed(
            &[
                ws.to_str().unwrap(),
                "--build-only",
                "--base-exe",
                base.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            cache,
            true,
            &[],
        )
    };
    let bad = t.path("cache-bad");
    let snap = bad.join("grammar").join(&g1);
    std::fs::create_dir_all(snap.join("src")).unwrap();
    std::fs::write(snap.join("src/node-types.json"), crate::node_types("other")).unwrap();
    let good = t.path("good-snap");
    std::fs::create_dir_all(good.join("src")).unwrap();
    std::fs::write(good.join("src/node-types.json"), crate::node_types("g1")).unwrap();
    for what in ["other node-types", "a link"] {
        if what == "a link" {
            std::fs::remove_dir_all(&snap).unwrap();
            std::os::unix::fs::symlink(&good, &snap).unwrap();
        }
        let (code, text) = build_with(&bad);
        assert_eq!(code, Some(2), "{what}: {text}");
        assert!(
            text.contains("is not a folder holding grammar")
                && !text.contains("building the working tree"),
            "{what}: {text}"
        );
    }
    let restamp = |named: &str, types: &str| {
        crate::stamp_grammar(&repo, named, types);
        t.commit("repo");
        t.git("repo", &["rev-parse", "HEAD"])
    };
    let refused = |rev: &str, says: &[&str]| {
        let (code, text) = grammar_of(rev);
        assert_eq!(code, Some(2), "{text}");
        for s in says {
            assert!(text.contains(s), "{s:?} not said: {text}");
        }
    };
    // Row 2: a commit the clone does not have.
    let missing = restamp("abcdef12", "g1");
    refused(
        &missing,
        &[
            &format!("revision ({missing}) names grammar abcdef12"),
            "does not have: fetch the grammar clone",
        ],
    );
    // A short hash two commits share (messages found offline: their ids both start
    // 37d1de2 with this identity and date).
    for msg in ["a1579", "a14581"] {
        let out = crate::git::scratch(&t.path("grammar"))
            .env("GIT_AUTHOR_DATE", "1700000000 +0000")
            .env("GIT_COMMITTER_DATE", "1700000000 +0000")
            .args([
                "commit-tree",
                "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
                "-m",
                msg,
            ])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).starts_with("37d1de2"),
            "precondition: {out:?}"
        );
    }
    let ambiguous = restamp("37d1de2", "g1");
    refused(
        &ambiguous,
        &["names grammar 37d1de2, which is ambiguous", "(2 commits)"],
    );
    // Row 3: the commit's node-types.json is not the sidecar's.
    let hex = |types: &str| -> String {
        Sha256::digest(crate::node_types(types).as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let other = restamp(&g1[..8], "other");
    refused(
        &other,
        &[
            &format!("names grammar {}", &g1[..12]),
            &format!(
                "hashes {}, but its sidecar says {}",
                hex("g1"),
                hex("other")
            ),
        ],
    );
    // Row 4: no stamp, two, one with no commit.
    let stamp = repo.join("src/engine/gate/cache_prune.rs");
    let line = std::fs::read_to_string(&stamp).unwrap();
    std::fs::write(&stamp, "// none\n").unwrap();
    t.commit("repo");
    refused(
        "HEAD",
        &[
            "has no tree-sitter-al.commit, and 0 CACHE_VERSION_GRAMMAR stamps",
            "it names no grammar",
        ],
    );
    std::fs::write(&stamp, format!("{line}{line}")).unwrap();
    t.commit("repo");
    refused("HEAD", &["and 2 CACHE_VERSION_GRAMMAR stamps"]);
    let named_none = restamp("v5", "g1");
    refused(&named_none, &["names no grammar commit"]);
    // ⟨TLS-360⟩ Row 5: an old stamp left in a block comment and the real item over two
    // lines: only the real one counts. A stamp found only in a comment is no stamp.
    restamp(&g1[..8], "g1");
    std::fs::write(
        &stamp,
        format!(
            "/* old:\npub const CACHE_VERSION_GRAMMAR: &str = \
             \"tree-sitter-al-test-abcdef12-native\";\n*/\n\
             pub const CACHE_VERSION_GRAMMAR: &str =\n    \"tree-sitter-al-test-{}-native\";\n",
            &g1[..8]
        ),
    )
    .unwrap();
    t.commit("repo");
    assert_eq!(grammar_of("HEAD"), (Some(0), format!("{g1}\n")));
    std::fs::write(&stamp, format!("// {line}")).unwrap();
    t.commit("repo");
    refused("HEAD", &["and 0 CACHE_VERSION_GRAMMAR stamps"]);
    // ⟨TLS-512⟩ tree-sitter-al.commit counts, with no stamp or one of the same commit. A stamp
    // that names another is refused, and so is a file that names no commit: neither is picked.
    let pin = |text: &str| {
        std::fs::write(repo.join("tree-sitter-al.commit"), text).unwrap();
        t.commit("repo");
    };
    pin(&format!("{g1}\n"));
    assert_eq!(grammar_of("HEAD"), (Some(0), format!("{g1}\n")));
    for other in ["abcdef12", "v5"] {
        restamp(other, "g1");
        refused("HEAD", &["make them name one commit", &g1, other]);
    }
    restamp(&g1[..8], "g1");
    assert_eq!(grammar_of("HEAD"), (Some(0), format!("{g1}\n")));
    // A file git cannot read (its blob is gone) is not a missing one: the stamp stays unasked.
    let blob = t.git("repo", &["rev-parse", "HEAD:tree-sitter-al.commit"]);
    let blob = repo.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    let bytes = std::fs::read(&blob).unwrap();
    std::fs::remove_file(&blob).unwrap();
    refused("HEAD", &["git cannot read tree-sitter-al.commit"]);
    std::fs::write(&blob, bytes).unwrap();
    for bad in ["", "main\n", &g1[..8], &format!("{g1}\n{g1}\n")] {
        pin(bad);
        refused("HEAD", &["does not hold one commit of 40 hex digits"]);
    }
    std::fs::remove_file(repo.join("tree-sitter-al.commit")).unwrap();
    std::fs::write(&stamp, "// none\n").unwrap();

    // A real run: `--warm` of a commit whose grammar is missing refuses before it builds.
    let (code, text) = t.speed(&["--warm", &missing], &cache, true, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains(&format!("REFUSED: warm {missing}")) && !text.contains("building"),
        "{text}"
    );
    // The working tree, its files read from disk, names no commit: `--build-only` refuses,
    // nothing built. ⟨TLS-512⟩ Without the file the stamp is asked, with one it is not.
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    for (file, why) in [
        (None, "has no tree-sitter-al.commit"),
        (Some("main\n"), "does not hold one commit of 40 hex digits"),
    ] {
        if let Some(text) = file {
            std::fs::write(repo.join("tree-sitter-al.commit"), text).unwrap();
        }
        let (code, text) = t.speed(
            &[
                ws.to_str().unwrap(),
                "--build-only",
                "--base-exe",
                base.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            &cache,
            true,
            &[],
        );
        assert_eq!(code, Some(2), "{text}");
        assert!(
            text.contains("REFUSED: the head (the working tree)")
                && text.contains(why)
                && !text.contains("building the working tree"),
            "{why}: {text}"
        );
    }
}

/// ⟨TLS-298⟩ cdo-speed's wait for its build lock is bounded
/// (CDO_SPEED_BUILD_LOCK_WAIT_S): a holder that does not let go (here a `flock -o`
/// holding gate-release's lock) never hangs it. Past the bound, in every mode that
/// builds (⟨TLS-308⟩ `--no-build` takes no build lock: it never reads gate-release),
/// it REFUSES (r1, the orchestrator's yes): exit 2, its own last line `cdo-speed:
/// REFUSED: ...` naming the holder, speed.json `verdict: REFUSED`, and nothing done
/// in gate-release or the cache (no build, copy, stamp change or kept binary). A bad
/// bound and a lock that cannot be opened refuse too. ⟨TLS-307⟩ A cache hit reads no
/// gate-release and takes no build lock (it is looked up before it): a holder does
/// not stop it.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls298/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_refuses_without_its_build_lock() {
    let t = Throwaway::new();
    let cache = t.path("cache");
    assert!(t.build_keeps(&cache, &[]), "precondition: a kept binary");
    let lock = t.path("target/gate-release/.cdo-speed-build.lock");
    let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let run = |mode: &str, cache: &std::path::Path, wait: &str| {
        t.speed(
            &[
                ws.to_str().unwrap(),
                mode,
                "--base-exe",
                base.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--run-token",
                "tok",
            ],
            cache,
            true,
            // The slot settings: a `--no-build` that went on to its timing fails
            // at once on the placeholder base instead of waiting for the host's
            // builds.
            &[
                ("CDO_SPEED_BUILD_LOCK_WAIT_S", wait),
                ("CDO_SLOT_MEM_MIN_GB", "0"),
                ("CDO_SLOT_BUILD_NAMES", "tls89-none"),
                ("CDO_SLOT_BUILD_SCRIPTS", "tls89-none"),
                (
                    "CDO_SLOT_TEST_KEEPER_OWNER",
                    crate::clean_env::test_process_mark(),
                ),
                ("CDO_SPEED_INSTR", "0"),
                ("CDO_SPEED_CALM_WAIT_S", "0"),
                ("CDO_SPEED_HOST_PRESSURE_FILE", "/dev/null"),
                ("CDO_SPEED_PRESSURE_FILE", "/dev/null"),
            ],
        )
    };
    // ⟨TLS-400⟩ In a process group of its own, which `Reap`'s drop kills whole: killing
    // `flock` alone left its `sh -c sleep 60` holding the test's output (nextest's LEAK).
    let hold = || {
        let child = crate::cdo_slot::Reap(
            crate::cdo_slot::owned(
                crate::clean_env::command("flock")
                    .arg("-o")
                    .arg(&lock)
                    .args(["-c", "sleep 60"]),
            )
            .spawn()
            .expect("spawn flock"),
        );
        let held = (0..400).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            !crate::clean_env::command("flock")
                .arg("-n")
                .arg(&lock)
                .arg("true")
                .status()
                .unwrap()
                .success()
        });
        assert!(held, "the holder never took the lock");
        child
    };
    let end = |c: crate::cdo_slot::Reap| drop(c);

    // cached_tree_binary's own line.
    const HIT: &str = "head: the working tree's binary from the cache";
    let verdict = || {
        let j: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("speed.json")).unwrap())
                .unwrap();
        j["verdict"].as_str().unwrap_or_default().to_string()
    };
    // ⟨TLS-307⟩ A cache hit, the lock held: the cached binary, no build lock, no build.
    let holder = hold();
    let (code, text) = run("--build-only", &cache, "1");
    end(holder);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(HIT), "{text}");
    assert!(!text.contains("waiting for the build lock"), "{text}");

    // Held past the bound, a build to make: REFUSED (its own last line, speed.json),
    // exit 2; nothing built, kept, copied or unstamped.
    let fresh = t.path("cache-fresh");
    {
        let (mode, cache) = ("--build-only", &fresh);
        let _ = std::fs::remove_dir_all(&out);
        let holder = hold();
        let holder_pid = holder.id();
        let (code, text) = run(mode, cache, "1");
        end(holder);
        assert_eq!(code, Some(2), "{mode}: {text}");
        assert!(text.contains("waiting for the build lock"), "{text}");
        let last = text.lines().last().unwrap_or_default();
        assert!(
            last.starts_with("cdo-speed: REFUSED: build lock busy after 1 s (")
                && last.ends_with(&format!(
                    "held by pid {holder_pid} (cwd {})",
                    std::env::current_dir().unwrap().display()
                )),
            "{mode}: {text}"
        );
        assert!(
            !text.contains("UNSTABLE") && !text.contains("FAIL"),
            "{text}"
        );
        assert_eq!(verdict(), "REFUSED", "{mode}: {text}");
        assert!(!text.contains(HIT), "a cache hit without the lock: {text}");
        assert!(!text.contains("building the working tree"), "{text}");
        assert!(!out.join("head-alsem").exists(), "copied unlocked: {text}");
        assert!(t.stamp_file().exists(), "the stamp moved unlocked: {text}");
        assert!(
            !fresh.join("trees").join(t.key()).exists(),
            "kept without the lock: {text}"
        );
    }

    // ⟨TLS-308⟩ `--no-build` reads only its record and private copy, never
    // gate-release, so it takes no build lock: a holder does not stop it.
    let _ = std::fs::remove_dir_all(&out);
    let (code, text) = run("--build-only", &cache, "1");
    assert_eq!(code, Some(0), "{text}");
    assert!(
        out.join("head-cached.json").exists(),
        "precondition: {text}"
    );
    let holder = hold();
    let (_, text) = run("--no-build", &cache, "1");
    end(holder);
    assert!(!text.contains("waiting for the build lock"), "{text}");
    assert!(
        text.contains("head: the cache binary --build-only recorded"),
        "{text}"
    );

    // A bound that is no number of seconds, or a lock that cannot be opened.
    let (code, text) = run("--build-only", &fresh, "soon");
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("cdo-speed: REFUSED: CDO_SPEED_BUILD_LOCK_WAIT_S ('soon')"),
        "{text}"
    );
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let (code, text) = run("--build-only", &fresh, "1");
    std::fs::remove_dir(&lock).unwrap();
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("cannot be opened"), "{text}");
    assert_eq!(verdict(), "REFUSED", "{text}");

    // sol r2: a speed.json that is no regular file (a folder) never crashes the
    // report: exit 2, the REFUSED line last, no traceback.
    std::fs::remove_file(out.join("speed.json")).unwrap();
    std::fs::create_dir(out.join("speed.json")).unwrap();
    let holder = hold();
    let (code, text) = run("--build-only", &fresh, "1");
    end(holder);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("speed.json not written"), "{text}");
    assert!(!text.contains("Traceback"), "{text}");
    assert!(
        text.lines()
            .last()
            .unwrap_or_default()
            .starts_with("cdo-speed: REFUSED: build lock busy"),
        "{text}"
    );
}

/// ⟨TLS-307⟩ The admission tests' world: a [`Throwaway`] with a CDO slot folder of
/// its own (`slot`), its stub cargo logging each build to `builds.log` and waiting
/// for `build-go` ([`CARGO_PROBE`]; made here, so a build does not wait), and the
/// timings these tests start: each a separate `cdo-slot acquire --bind <a live
/// sleeper> --timed` of another owner. Host builds are never counted
/// (`CDO_SLOT_BUILD_NAMES`); every child leads a process group its `Reap` kills.
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls307/proofs.md.
#[cfg(target_os = "linux")]
struct Admit {
    t: Throwaway,
}

#[cfg(target_os = "linux")]
impl Admit {
    fn new() -> Admit {
        let t = Throwaway::new();
        std::fs::write(t.path("build-go"), "").unwrap();
        Admit { t }
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        let p = |r: &str| self.t.path(r).display().to_string();
        vec![
            ("CDO_SLOT_DIR", p("slot")),
            ("CDO_SLOT_MEM_MIN_GB", "0".into()),
            ("CDO_SLOT_POLL_S", "1".into()),
            ("CDO_SLOT_TIMED_GRACE_S", "0".into()),
            ("CDO_SLOT_TIMED_WAIT_S", "60".into()),
            ("CDO_SLOT_BUILD_NAMES", "tls89-none".into()),
            ("CDO_SLOT_BUILD_SCRIPTS", "tls89-none".into()),
            (
                "CDO_SLOT_TEST_KEEPER_OWNER",
                crate::clean_env::test_process_mark().into(),
            ),
            ("BUILD_LOG", p("builds.log")),
            ("BUILD_GO", p("build-go")),
            ("CDO_SPEED_INSTR", "0".into()),
            ("CDO_SPEED_CALM_WAIT_S", "0".into()),
            ("CDO_SPEED_HOST_PRESSURE_FILE", "/dev/null".into()),
            ("CDO_SPEED_PRESSURE_FILE", "/dev/null".into()),
        ]
    }

    /// `--build-only` of the working tree with `cache`, the base a given binary.
    fn build_only(&self) -> Vec<String> {
        [
            self.t.path("ws"),
            "--build-only".into(),
            "--base-exe".into(),
            self.t.path("base-alsem"),
            "--out".into(),
            self.t.path("out"),
        ]
        .iter()
        .map(|p| p.display().to_string())
        .collect()
    }

    /// cdo-speed `args` with `cache` and `extra` env, its output in `<log>`, started.
    fn spawn(
        &self,
        args: &[String],
        cache: &std::path::Path,
        extra: &[(&'static str, String)],
        log: &str,
    ) -> crate::cdo_slot::Reap {
        let mut env = self.env();
        env.extend_from_slice(extra);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let f = std::fs::File::create(self.t.path(log)).unwrap();
        let mut cmd = self.t.speed_cmd(&args, cache, true, &env);
        cmd.env("CLAUDE_CODE_SESSION_ID", "speed")
            .stdout(f.try_clone().unwrap())
            .stderr(f);
        crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    }

    /// The same, run to its end: (exit, output).
    fn run(
        &self,
        args: &[String],
        cache: &std::path::Path,
        extra: &[(&'static str, String)],
    ) -> (Option<i32>, String) {
        let mut c = self.spawn(args, cache, extra, "run.log");
        let code = c.wait().unwrap().code();
        (code, self.read("run.log"))
    }

    /// `cdo-slot <args>` as session `session`, its output in `<log>`, started.
    fn slot(&self, session: &str, args: &[&str], log: &str) -> crate::cdo_slot::Reap {
        let f = std::fs::File::create(self.t.path(log)).unwrap();
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(self.t.path("repo/scripts/cdo-slot"))
            .args(args)
            .envs(self.env())
            .env("CLAUDE_CODE_SESSION_ID", session)
            .stdout(f.try_clone().unwrap())
            .stderr(f);
        crate::on_host(&mut cmd, "x86_64");
        crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    }

    /// A live sleeper, to bind a hold or a timing to.
    fn sleeper(&self) -> crate::cdo_slot::Reap {
        let mut cmd = crate::clean_env::command("sleep");
        cmd.arg("600");
        crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    }

    /// Another owner's timing, started; (its sleeper: drop it to end the timing,
    /// the acquire: it exits 0 once the timing is live; output in `timing.log`).
    fn timing(&self) -> (crate::cdo_slot::Reap, crate::cdo_slot::Reap) {
        let sleeper = self.sleeper();
        let pid = sleeper.id().to_string();
        let acq = self.slot(
            "timer",
            &[
                "acquire", "lane", "a timing", "--wait", "--bind", &pid, "--timed",
            ],
            "timing.log",
        );
        (sleeper, acq)
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.t.path(rel)).unwrap_or_default()
    }

    fn builds(&self) -> String {
        self.read("builds.log")
    }

    /// `lock` held by another process until `<go>` exists.
    fn hold(&self, lock: &std::path::Path, go: &str) -> crate::cdo_slot::Reap {
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let go = self.t.path(go);
        let mut cmd = crate::clean_env::command("flock");
        cmd.arg("-o").arg(lock).args([
            "-c",
            &format!(
                "timeout 300 sh -c \"until [ -e '{}' ]; do sleep 0.05; done\"",
                go.display()
            ),
        ]);
        let h = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
        until(10, "the holder never took the lock", || !lock_free(lock));
        h
    }

    fn build_lock(&self) -> std::path::PathBuf {
        self.t.path("target/gate-release/.cdo-speed-build.lock")
    }
}

/// Wait up to `secs` seconds for `f`, else fail with `what`.
#[cfg(target_os = "linux")]
pub(crate) fn until(secs: u64, what: &str, mut f: impl FnMut() -> bool) {
    let t0 = std::time::Instant::now();
    while !f() {
        assert!(t0.elapsed().as_secs() < secs, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Waits until `pid` waits quietly for `lock`, which another process (`flock -o`) holds: in
/// `slot`'s quiet state, with a second process that has the lock open, and still a second
/// later. ⟨TLS-337⟩ Quiet alone proves no wait: every lock, a free one too, is taken in that
/// state, and on a busy machine two such moments were a second apart.
#[cfg(target_os = "linux")]
pub(crate) fn parked(slot: &std::path::Path, pid: u32, lock: &std::path::Path) {
    let has_it_open = |p: &std::fs::DirEntry| {
        std::fs::read_dir(p.path().join("fd")).is_ok_and(|d| {
            d.flatten()
                .any(|f| std::fs::read_link(f.path()).is_ok_and(|to| to == lock))
        })
    };
    let waits = || {
        let quiet = std::fs::read_dir(slot.join("quiet")).is_ok_and(|d| {
            d.flatten().any(|e| {
                let name = e.file_name();
                name.to_string_lossy().starts_with(&format!("{pid}."))
            })
        });
        let procs = std::fs::read_dir("/proc").unwrap().flatten();
        quiet && procs.filter(has_it_open).count() >= 2
    };
    until(60, "the run never waited quietly for the lock", || {
        waits() && {
            std::thread::sleep(std::time::Duration::from_secs(1));
            waits()
        }
    });
}

/// Whether another open can take `lock` now (`flock -n`).
#[cfg(target_os = "linux")]
pub(crate) fn lock_free(lock: &std::path::Path) -> bool {
    crate::clean_env::command("flock")
        .arg("-n")
        .arg(lock)
        .arg("true")
        .status()
        .unwrap()
        .success()
}

/// An acquire that ends within `secs` seconds; its exit.
#[cfg(target_os = "linux")]
pub(crate) fn ends_within(c: &mut crate::cdo_slot::Reap, secs: u64, what: &str) -> Option<i32> {
    let mut code = None;
    until(secs, what, || {
        code = c.try_wait().unwrap().map(|s| s.code());
        code.is_some()
    });
    code.unwrap()
}

#[cfg(target_os = "linux")]
fn now_ns() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// The `<ns>` of `builds.log`'s first `start <ns> ...` line.
#[cfg(target_os = "linux")]
fn build_start(builds: &str) -> u128 {
    builds
        .lines()
        .find_map(|l| l.strip_prefix("start "))
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no build: {builds}"))
}

/// ⟨TLS-307⟩ (T1) cdo-speed checks in to the CDO slot (`enter`, `enter --wait`)
/// before it takes the build lock: while another owner's timing runs, it waits
/// there not holding it, and no cargo starts; it builds once the timing ends. (The
/// cache lock: [`speed_checks_in_before_the_cache_lock`].)
#[cfg(target_os = "linux")]
#[test]
fn speed_checks_in_before_any_lock() {
    let a = Admit::new();
    let cache = a.t.path("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let (sleeper, mut acq) = a.timing();
    assert_eq!(
        ends_within(&mut acq, 30, "the timing never started"),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    let mut speed = a.spawn(&a.build_only(), &cache, &[], "speed.log");
    until(60, "cdo-speed never waited for the timing", || {
        a.read("speed.log")
            .contains("cdo-speed: waiting for the CDO timing to end")
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(
        lock_free(&a.build_lock()),
        "it waited holding the build lock"
    );
    assert_eq!(a.builds(), "", "cargo started under the timing");
    drop(sleeper);
    let status = speed.wait().unwrap();
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(a.builds().starts_with("start "), "{text}");
}

/// ⟨TLS-307 r1, sol / Fable I4⟩ (T1c) The same before the speed cache's lock, on
/// both paths that really take it: the head lookup with a head entry present
/// (`--build-only`), and `cached_binary` (`--warm`). While another owner's timing
/// runs, the run waits in `enter --wait` with the cache lock free.
#[cfg(target_os = "linux")]
#[test]
fn speed_checks_in_before_the_cache_lock() {
    let a = Admit::new();
    let cache = a.t.path("cache");
    assert!(a.t.build_keeps(&cache, &[]), "precondition: a head entry");
    let head = a.t.git("repo", &["rev-parse", "HEAD"]);
    for (args, name) in [
        (a.build_only(), "cdo-speed"),
        (vec!["--warm".to_string(), head], "cdo-speed-warm"),
    ] {
        let (sleeper, mut acq) = a.timing();
        assert_eq!(
            ends_within(&mut acq, 30, "the timing never started"),
            Some(0),
            "{}",
            a.read("timing.log")
        );
        let mut speed = a.spawn(&args, &cache, &[], "speed.log");
        let line = format!("{name}: waiting for the CDO timing to end");
        until(60, "cdo-speed never waited for the timing", || {
            a.read("speed.log").contains(&line)
        });
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert!(
            lock_free(&cache.join("lock")),
            "{name}: it waited holding the cache lock: {}",
            a.read("speed.log")
        );
        drop(sleeper);
        let status = speed.wait().unwrap();
        assert_eq!(status.code(), Some(0), "{name}: {}", a.read("speed.log"));
    }
}

/// ⟨TLS-307 r1, sol blocker / Fable I1⟩ The compilers deciding gate-release's reset
/// are read under the build lock, after its wait: the folder is stamped with the
/// old compilers, `cc` changes while the run waits for the lock, and the run resets
/// the folder (a read from before the wait would match the stamp and reuse the old
/// compilers' objects).
#[cfg(target_os = "linux")]
#[test]
fn speed_reads_the_compilers_under_the_build_lock() {
    let a = Admit::new();
    let holder = a.hold(&a.build_lock(), "holder-go");
    let mut speed = a.spawn(&a.build_only(), &a.t.path("cache"), &[], "speed.log");
    until(60, "cdo-speed never waited for the build lock", || {
        a.read("speed.log").contains("waiting for the build lock")
    });
    std::fs::write(a.t.path("tools/cc.txt"), "cc (stub) 15\n").unwrap();
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    let status = speed.wait().unwrap();
    drop(holder);
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!(
            "the compilers now {}: resetting its release-fast folder",
            a.t.rid()
        )),
        "no reset for the new compilers: {text}"
    );
}

/// ⟨TLS-357, sol #4⟩ The working tree's grammar is derived again under the build lock: a
/// tree restamped to another grammar commit while the run waited for the lock is refused
/// (exit 2), never built from the snapshot made before the wait.
#[cfg(target_os = "linux")]
#[test]
fn speed_refuses_a_tree_that_names_another_grammar_after_the_lock_wait() {
    let a = Admit::new();
    let g2 = crate::grammar_commit(&a.t.path("grammar"), "g2", "g2");
    let holder = a.hold(&a.build_lock(), "holder-go");
    let mut speed = a.spawn(&a.build_only(), &a.t.path("cache"), &[], "speed.log");
    until(60, "cdo-speed never waited for the build lock", || {
        a.read("speed.log").contains("waiting for the build lock")
    });
    crate::stamp_grammar(&a.t.path("repo"), &g2, "g2");
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    let status = speed.wait().unwrap();
    drop(holder);
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(2), "{text}");
    assert!(
        text.contains(&format!("and names {} now", &g2[..12])),
        "{text}"
    );
    assert_eq!(a.builds(), "", "it built: {text}");
}

/// ⟨TLS-307⟩ (T2) A wait for the build lock is quiet, so a timing starts meanwhile
/// (its drain does not count the parked run); once the lock is free the run takes
/// it, is admitted again, sees the timing, lets the lock go and waits for the
/// timing holding no lock (probed while it waits there); its cargo starts only
/// after the timing.
#[cfg(target_os = "linux")]
#[test]
fn speed_waits_for_the_build_lock_quiet_and_lets_it_go_for_a_timing() {
    let a = Admit::new();
    let cache = a.t.path("cache");
    let lock = a.build_lock();
    let holder = a.hold(&lock, "holder-go");
    let mut speed = a.spawn(&a.build_only(), &cache, &[], "speed.log");
    until(60, "cdo-speed never waited for the build lock", || {
        a.read("speed.log").contains("waiting for the build lock")
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    let (sleeper, mut acq) = a.timing();
    assert_eq!(
        ends_within(
            &mut acq,
            90,
            "the timing waited on a run parked on the build lock"
        ),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    until(
        30,
        "cdo-speed never waited for the timing after the lock",
        || {
            a.read("speed.log")
                .contains("cdo-speed: waiting for the CDO timing to end")
        },
    );
    assert!(
        lock_free(&lock),
        "it kept the build lock while it waited for the timing: {}",
        a.read("speed.log")
    );
    assert_eq!(a.builds(), "", "cargo started under the timing");
    let ended = now_ns();
    drop(sleeper);
    let status = speed.wait().unwrap();
    drop(holder);
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        build_start(&a.builds()) > ended,
        "cargo started inside the timing: {text}"
    );
}

/// ⟨TLS-307, sol r4⟩ (T2w) The same for the cache lock on `cached_binary`'s path,
/// the one `--warm` takes: parked quiet on the cache lock while a timing starts;
/// after the lock is free, it lets it go and waits for the timing holding no lock.
#[cfg(target_os = "linux")]
#[test]
fn speed_warm_lets_the_cache_lock_go_for_a_timing() {
    let a = Admit::new();
    let cache = a.t.path("cache");
    let lock = cache.join("lock");
    let holder = a.hold(&lock, "holder-go");
    let head = a.t.git("repo", &["rev-parse", "HEAD"]);
    let mut speed = a.spawn(&["--warm".into(), head], &cache, &[], "speed.log");
    parked(&a.t.path("slot"), speed.id(), &cache.join("lock"));
    let (sleeper, mut acq) = a.timing();
    assert_eq!(
        ends_within(
            &mut acq,
            90,
            "the timing waited on a run parked on the cache lock"
        ),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    until(
        30,
        "the warm never waited for the timing after the lock",
        || {
            a.read("speed.log")
                .contains("cdo-speed-warm: waiting for the CDO timing to end")
        },
    );
    assert!(
        lock_free(&lock),
        "it kept the cache lock while it waited for the timing: {}",
        a.read("speed.log")
    );
    assert_eq!(a.builds(), "", "cargo started under the timing");
    drop(sleeper);
    let status = speed.wait().unwrap();
    drop(holder);
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(a.builds().starts_with("start "), "{text}");
}

/// ⟨TLS-307⟩ (T2c) The head's cache lookup waits for the cache lock outside the
/// build lock: parked there (the test holds the cache lock), the build lock is
/// free and a timing starts.
#[cfg(target_os = "linux")]
#[test]
fn speed_head_lookup_waits_outside_the_build_lock() {
    let a = Admit::new();
    let cache = a.t.path("cache");
    assert!(a.t.build_keeps(&cache, &[]), "precondition: a kept binary");
    let holder = a.hold(&cache.join("lock"), "holder-go");
    let mut speed = a.spawn(&a.build_only(), &cache, &[], "speed.log");
    parked(&a.t.path("slot"), speed.id(), &cache.join("lock"));
    assert!(
        lock_free(&a.build_lock()),
        "the lookup waited under the build lock: {}",
        a.read("speed.log")
    );
    let (sleeper, mut acq) = a.timing();
    assert_eq!(
        ends_within(&mut acq, 90, "the timing waited on the parked lookup"),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    drop(sleeper);
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    let status = speed.wait().unwrap();
    drop(holder);
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains("head: the working tree's binary from the cache"),
        "{text}"
    );
}

/// ⟨TLS-307⟩ (T2p) A built head is kept (published to `trees/`) after the build
/// lock is let go: parked on the cache lock to publish, the build lock is free.
/// ⟨TLS-357⟩ The cache lock is taken once the build runs: the run takes it before the
/// build too, for its grammar snapshot.
#[cfg(target_os = "linux")]
#[test]
fn speed_keeps_its_binary_outside_the_build_lock() {
    let a = Admit::new();
    let cache = a.t.path("cache");
    std::fs::remove_file(a.t.path("build-go")).unwrap();
    let mut speed = a.spawn(&a.build_only(), &cache, &[], "speed.log");
    until(60, "no build", || !a.builds().is_empty());
    let holder = a.hold(&cache.join("lock"), "holder-go");
    std::fs::write(a.t.path("build-go"), "").unwrap();
    parked(&a.t.path("slot"), speed.id(), &cache.join("lock"));
    assert!(
        lock_free(&a.build_lock()),
        "it waited to publish under the build lock: {}",
        a.read("speed.log")
    );
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    let status = speed.wait().unwrap();
    drop(holder);
    let text = a.read("speed.log");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(text.contains("kept the working tree's binary"), "{text}");
}

/// ⟨TLS-307⟩ (T3) An admitted cdo-speed counts as a build while its cargo runs: a
/// timing names its PID as an entry and starts only after the build ends.
#[cfg(target_os = "linux")]
#[test]
fn speed_counts_as_a_build_while_it_builds() {
    let a = Admit::new();
    std::fs::remove_file(a.t.path("build-go")).unwrap();
    let mut speed = a.spawn(&a.build_only(), &a.t.path("cache"), &[], "speed.log");
    until(60, "no build", || !a.builds().is_empty());
    let (sleeper, mut acq) = a.timing();
    let entry = format!("PID {} (entry)", speed.id());
    until(30, "the timing never named the run as a build", || {
        a.read("timing.log").contains(&entry)
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(
        acq.try_wait().unwrap().is_none(),
        "the timing started beside the build: {}",
        a.read("timing.log")
    );
    std::fs::write(a.t.path("build-go"), "").unwrap();
    assert_eq!(
        ends_within(&mut acq, 30, "the timing never started"),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    // Built, it waits (holding no lock) for this timing before it keeps its binary.
    drop(sleeper);
    let status = speed.wait().unwrap();
    assert_eq!(status.code(), Some(0), "{}", a.read("speed.log"));
}

/// ⟨TLS-307⟩ (T4) Built, cdo-speed is quiet while it queues for its timed hold: the
/// holder's own timing is not refused as a cycle (exit 6) on the queued run; it
/// starts (exit 4: the hold is already the holder's), and the ticket stays queued.
#[cfg(target_os = "linux")]
#[test]
fn speed_is_quiet_while_it_queues_for_its_timed_hold() {
    let a = Admit::new();
    let hs = a.sleeper();
    let pid = hs.id().to_string();
    // A hand hold (unbound): the holder's session shares it with its timing.
    let mut hold = a.slot("holder", &["acquire", "holder", "a hold"], "hold.log");
    assert_eq!(
        ends_within(&mut hold, 30, "no hold"),
        Some(0),
        "{}",
        a.read("hold.log")
    );
    let base = a.t.path("base-alsem").display().to_string();
    let args: Vec<String> = vec![
        a.t.path("ws").display().to_string(),
        "--base-exe".into(),
        base.clone(),
        "--head-exe".into(),
        base,
        "--out".into(),
        a.t.path("out").display().to_string(),
    ];
    let _speed = a.spawn(&args, &a.t.path("cache"), &[], "speed.log");
    let queue = a.t.path("slot/queue");
    until(60, "cdo-speed never queued for the slot", || {
        std::fs::read_dir(&queue).is_ok_and(|d| d.count() > 0)
    });
    let mut timed = a.slot(
        "holder",
        &["acquire", "holder", "a timing", "--bind", &pid, "--timed"],
        "timed.log",
    );
    let t0 = std::time::Instant::now();
    let code = loop {
        if let Some(s) = timed.try_wait().unwrap() {
            break s.code();
        }
        assert!(
            t0.elapsed().as_secs() < 60,
            "the holder's timing never ended its wait: {}\n{}",
            a.read("timed.log"),
            a.read("speed.log")
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(code, Some(4), "{}", a.read("timed.log"));
    let mut status = a.slot("holder", &["status"], "status.log");
    status.wait().unwrap();
    assert!(
        a.read("status.log").contains("timed by"),
        "{}",
        a.read("status.log")
    );
    assert!(
        std::fs::read_dir(&queue).is_ok_and(|d| d.count() > 0),
        "the ticket left the queue: {}",
        a.read("speed.log")
    );
}

/// ⟨TLS-307⟩ (T5a/b/c) A quiet state that cannot be set or cleared stops the run
/// (exit 2, a `REFUSED:` line, speed.json `verdict: REFUSED`) at that point: (a) the
/// first `quiet on`, before the build lock: no cargo; (b) the first `quiet off`: no
/// cargo; (c) the `quiet on` before the timed hold (once the head's `trees/` entry
/// exists): no timed acquire. (d, r1 M1) A refused quiet before the publish's
/// cache-lock wait only warns: keeping is optional (exit 0, nothing kept). A wrapper
/// `scripts/cdo-slot` fails the chosen call and logs every call.
#[cfg(target_os = "linux")]
#[test]
fn speed_stops_when_its_quiet_state_fails() {
    use std::os::unix::fs::PermissionsExt;
    let a = Admit::new();
    let scripts = a.t.path("repo/scripts");
    std::fs::rename(scripts.join("cdo-slot"), scripts.join("cdo-slot.real")).unwrap();
    std::fs::write(
        scripts.join("cdo-slot"),
        "#!/usr/bin/env bash\necho \"$*\" >> \"$SLOT_LOG\"\n\
         if [ \"$1\" = quiet ]; then case \"$FAIL_QUIET\" in\n\
         on-first) [ \"$2\" = on ] && [ ! -e \"$SLOT_LOG.done\" ] && { : > \"$SLOT_LOG.done\"; exit 5; } ;;\n\
         off-first) [ \"$2\" = off ] && [ ! -e \"$SLOT_LOG.done\" ] && { : > \"$SLOT_LOG.done\"; exit 5; } ;;\n\
         on-after-entry) [ \"$2\" = on ] && [ -e \"$HEAD_ENTRY\" ] && exit 5 ;;\n\
         on-publish) [ \"$2\" = on ] && [ -s \"$BUILD_LOG\" ] && exit 5 ;;\n\
         esac; fi\nexec bash \"$(dirname \"$0\")/cdo-slot.real\" \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(
        scripts.join("cdo-slot"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    // Committed: a clean tree has a key, so (c) keeps its binary in `trees/`.
    a.t.commit("repo");
    let slot_log = a.t.path("slot-calls.log");
    let full: Vec<String> = a
        .build_only()
        .into_iter()
        .filter(|s| s != "--build-only")
        .collect();
    for (phase, args) in [
        ("on-first", a.build_only()),
        ("off-first", a.build_only()),
        ("on-after-entry", full),
        ("on-publish", a.build_only()),
    ] {
        let cache = a.t.path(&format!("cache-{phase}"));
        let entry = cache.join("trees").join(a.t.key()).join("alsem");
        let _ = std::fs::remove_file(a.t.path("builds.log"));
        let _ = std::fs::remove_file(&slot_log);
        let _ = std::fs::remove_file(a.t.path("slot-calls.log.done"));
        let _ = std::fs::remove_file(a.t.path("out/speed.json"));
        let (code, text) = a.run(
            &args,
            &cache,
            &[
                ("SLOT_LOG", slot_log.display().to_string()),
                ("FAIL_QUIET", phase.into()),
                ("HEAD_ENTRY", entry.display().to_string()),
            ],
        );
        let calls = std::fs::read_to_string(&slot_log).unwrap_or_default();
        if phase == "on-publish" {
            // ⟨r1, Fable M1⟩ Keeping is optional: a refused cache-lock wait only warns.
            assert_eq!(code, Some(0), "{phase}: {text}\n{calls}");
            assert!(
                text.contains("the working tree's binary was not kept"),
                "{phase}: {text}"
            );
            assert!(!entry.exists(), "{phase}: kept anyway: {text}");
            continue;
        }
        assert_eq!(code, Some(2), "{phase}: {text}\n{calls}");
        // ⟨r1, Fable M2⟩ A REFUSED line and verdict.
        assert!(
            text.contains("cdo-speed: REFUSED: could not set the CDO slot's quiet state"),
            "{phase}: {text}"
        );
        let verdict: serde_json::Value =
            serde_json::from_str(&a.read("out/speed.json")).unwrap_or_default();
        assert_eq!(verdict["verdict"], "REFUSED", "{phase}: {text}");
        if phase == "on-after-entry" {
            assert!(entry.exists(), "precondition: built and kept: {text}");
            assert!(!calls.contains("--timed"), "a timed acquire: {calls}");
        } else {
            assert_eq!(a.builds(), "", "{phase}: cargo ran: {text}");
        }
    }
}

/// `farm`: links to every program on this process's PATH but `without`.
#[cfg(target_os = "linux")]
fn link_farm(farm: &std::path::Path, without: &str) {
    std::fs::create_dir_all(farm).unwrap();
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap()) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let to = farm.join(e.file_name());
            if e.file_name() != without && !to.exists() && e.path().is_file() {
                let _ = std::os::unix::fs::symlink(e.path(), &to);
            }
        }
    }
}

/// ⟨TLS-307⟩ (T6) With no `flock` on PATH cdo-slot cannot admit the run: exit 2,
/// no cargo (no skip builds unchecked). PATH: the stubs, then links to every
/// program on this process's PATH but `flock`.
#[cfg(target_os = "linux")]
#[test]
fn speed_without_flock_builds_nothing() {
    let a = Admit::new();
    let farm = a.t.path("farm");
    link_farm(&farm, "flock");
    assert!(!farm.join("flock").exists() && farm.join("python3").exists());
    let path = format!(
        "{}:{}:{}",
        a.t.path("bin-ok").display(),
        a.t.path("tools").display(),
        farm.display()
    );
    let (code, text) = a.run(&a.build_only(), &a.t.path("cache"), &[("PATH", path)]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("cdo-speed: REFUSED: not admitted"), "{text}");
    assert_eq!(a.builds(), "", "cargo ran unchecked: {text}");
}

/// ⟨TLS-307⟩ (1b, T7) A profile folder aliased below the target root would be built
/// under two build locks: cdo-speed refuses it (exit 2, no cargo), for another
/// root's profile (A's `gate-release/release-fast` -> B's) and for another profile
/// of its own root (`gate-release/release-fast` -> `target/cdo`).
#[cfg(target_os = "linux")]
#[test]
fn speed_refuses_an_aliased_profile() {
    let a = Admit::new();
    let (ra, rb) = (a.t.path("A"), a.t.path("B"));
    std::fs::create_dir_all(ra.join("gate-release")).unwrap();
    std::fs::create_dir_all(rb.join("gate-release/release-fast")).unwrap();
    std::os::unix::fs::symlink(
        rb.join("gate-release/release-fast"),
        ra.join("gate-release/release-fast"),
    )
    .unwrap();
    let (code, text) = a.run(
        &a.build_only(),
        &a.t.path("cache"),
        &[("CARGO_TARGET_DIR", ra.display().to_string())],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("aliased below the target dir"), "{text}");
    assert_eq!(a.builds(), "", "cargo ran: {text}");

    std::fs::create_dir_all(a.t.path("target/cdo")).unwrap();
    std::os::unix::fs::symlink(
        a.t.path("target/cdo"),
        a.t.path("target/gate-release/release-fast"),
    )
    .unwrap();
    let (code, text) = a.run(&a.build_only(), &a.t.path("cache"), &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("aliased below the target dir"), "{text}");
    assert_eq!(a.builds(), "", "cargo ran: {text}");
}

/// ⟨TLS-307⟩ (1a) A relative CARGO_TARGET_DIR names the repo's folder, as cargo
/// (run in the repo) reads it, not the caller's cwd's: cdo-speed run from outside
/// the repo builds in `<repo>/rel/gate-release` and holds the build lock there.
#[cfg(target_os = "linux")]
#[test]
fn speed_relative_target_is_the_repos() {
    let a = Admit::new();
    let (code, text) = a.run(
        &a.build_only(),
        &a.t.path("cache"),
        &[("CARGO_TARGET_DIR", "rel".into())],
    );
    assert_eq!(code, Some(0), "{text}");
    let b = a.builds();
    let want = a.t.path("repo/rel/gate-release");
    assert!(
        b.lines()
            .next()
            .is_some_and(|l| l.ends_with(&format!(" {}", want.display()))),
        "{b}\n{text}"
    );
    assert!(b.contains("lock-held"), "{b}");
    assert!(!a.t.path("rel").exists(), "a folder under the cwd: {text}");
}

/// ⟨TLS-316⟩ With CARGO_TARGET_DIR unset, cdo-speed builds (and takes the build lock)
/// under the target dir cargo resolves (here a configured one, answered by `cargo
/// metadata`, asked once, in the repo), as ci-steps does, not under `<repo>/target`;
/// when cargo gives none, it refuses (exit 2) and builds nothing.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_resolves_cargos_target() {
    let a = Admit::new();
    let td = a.t.path("configured-target");
    let run = |meta: &str| {
        let mut env = a.env();
        env.push(("META_TD", meta.into()));
        let asked = a.t.path("metadata.log");
        let _ = std::fs::remove_file(&asked);
        env.push(("META_LOG", asked.display().to_string()));
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let args = a.build_only();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out =
            a.t.speed_cmd(&args, &a.t.path("cache"), true, &env)
                .env_remove("CARGO_TARGET_DIR")
                .output()
                .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let (code, text) = run("");
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("cdo-speed: REFUSED: cargo's target dir cannot be resolved"),
        "{text}"
    );
    assert_eq!(a.builds(), "", "cargo built in a guessed folder: {text}");

    let (code, text) = run(td.to_str().unwrap());
    assert_eq!(code, Some(0), "{text}");
    let b = a.builds();
    assert!(
        b.lines()
            .next()
            .is_some_and(|l| l.ends_with(&format!(" {}/gate-release", td.display()))),
        "{b}\n{text}"
    );
    assert!(b.contains("lock-held"), "{b}");
    assert!(!a.t.path("repo/target").exists(), "{text}");
    let repo = a.t.path("repo").canonicalize().unwrap();
    assert_eq!(
        a.read("metadata.log"),
        format!("{}\n", repo.display()),
        "{text}"
    );
}

/// ⟨TLS-316⟩ With neither `--out` nor CARGO_TARGET_DIR, the default output folder needs
/// cargo's target dir: during another owner's timing cdo-speed waits first and runs no
/// cargo, `cargo metadata` included.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_asks_cargo_nothing_before_it_is_admitted() {
    let a = Admit::new();
    let (_sleeper, mut acq) = a.timing();
    assert_eq!(
        ends_within(&mut acq, 30, "the timing never started"),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    let asked = a.t.path("metadata.log");
    let mut args = a.build_only();
    let out = args.iter().position(|s| s == "--out").unwrap();
    args.drain(out..out + 2);
    let env = [
        // Empty reads as unset.
        ("CARGO_TARGET_DIR", String::new()),
        (
            "META_TD",
            a.t.path("configured-target").display().to_string(),
        ),
        ("META_LOG", asked.display().to_string()),
    ];
    let _speed = a.spawn(&args, &a.t.path("cache"), &env, "speed.log");
    until(60, "cdo-speed neither waited nor ran cargo", || {
        asked.exists()
            || a.read("speed.log")
                .contains("cdo-speed: waiting for the CDO timing to end")
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        a.read("metadata.log") + &a.builds(),
        "",
        "cargo ran under the timing: {}",
        a.read("speed.log")
    );
}

/// ⟨TLS-316⟩ The world of the two tests below: a binary kept for the working tree's key
/// in another cache, a cdo-speed whose first head lookup in `cache` missed, parked on
/// the build lock (held until `holder-go`), and only then the kept entry copied into
/// `cache`. Returns (the cache, the lock's holder, the run; its output: `speed.log`).
#[cfg(target_os = "linux")]
fn kept_during_the_build_lock_wait(
    a: &Admit,
) -> (
    std::path::PathBuf,
    crate::cdo_slot::Reap,
    crate::cdo_slot::Reap,
) {
    let (kept, cache) = (a.t.path("kept"), a.t.path("cache"));
    assert!(a.t.build_keeps(&kept, &[]), "precondition: a kept binary");
    let holder = a.hold(&a.build_lock(), "holder-go");
    let speed = a.spawn(&a.build_only(), &cache, &[], "speed.log");
    until(60, "cdo-speed never waited for the build lock", || {
        a.read("speed.log").contains("waiting for the build lock")
    });
    let entry = std::path::Path::new("trees").join(a.t.key());
    crate::copy_dir(&kept.join(&entry), &cache.join(&entry));
    assert_eq!(a.builds(), "", "precondition: nothing built yet");
    (cache, holder, speed)
}

/// ⟨TLS-316⟩ A binary kept for this tree while the run waited for the build lock is
/// used: the cache is looked up again under the lock, and cargo never runs.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_looks_again_after_the_build_lock() {
    let a = Admit::new();
    let (_, _holder, mut speed) = kept_during_the_build_lock_wait(&a);
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    let code = ends_within(&mut speed, 120, "cdo-speed never ended");
    let text = a.read("speed.log");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(a.builds(), "", "cargo ran for a kept binary: {text}");
    assert!(
        text.contains("head: the working tree's binary from the cache"),
        "{text}"
    );
}

/// ⟨TLS-316⟩ That second lookup never waits for the cache lock (it runs under the build
/// lock): with the cache lock held until cargo starts, it is a miss and cargo starts.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_never_waits_for_the_cache_under_the_build_lock() {
    let a = Admit::new();
    let (cache, _holder, mut speed) = kept_during_the_build_lock_wait(&a);
    let _cache_holder = a.hold(&cache.join("lock"), "cache-go");
    std::fs::write(a.t.path("holder-go"), "").unwrap();
    until(
        60,
        "cdo-speed waited for the cache lock under the build lock",
        || !a.builds().is_empty(),
    );
    std::fs::write(a.t.path("cache-go"), "").unwrap();
    let code = ends_within(&mut speed, 120, "cdo-speed never ended");
    let text = a.read("speed.log");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("the head cache is busy"), "{text}");
}

/// ⟨TLS-316⟩ The variables a GitHub runner sets, as this crate's tests give them to the
/// scripts: GitHub's own machine, either variable alone (an accidental export), and a
/// self-hosted runner. Only the first is exempt from a local run's checks.
#[cfg(target_os = "linux")]
const RUNNERS: [(&str, &[(&str, &str)]); 4] = [
    (
        "hosted",
        &[
            ("GITHUB_ACTIONS", "true"),
            ("RUNNER_ENVIRONMENT", "github-hosted"),
        ],
    ),
    ("alone", &[("GITHUB_ACTIONS", "true")]),
    (
        "no GITHUB_ACTIONS",
        &[("RUNNER_ENVIRONMENT", "github-hosted")],
    ),
    (
        "self-hosted",
        &[
            ("GITHUB_ACTIONS", "true"),
            ("RUNNER_ENVIRONMENT", "self-hosted"),
        ],
    ),
];

/// ⟨TLS-316⟩ cdo-speed checks in to the CDO slot whatever GitHub variables are set:
/// during another owner's timing it waits and starts no cargo.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_checks_in_on_a_github_runner_too() {
    let a = Admit::new();
    let (_sleeper, mut acq) = a.timing();
    assert_eq!(
        ends_within(&mut acq, 30, "the timing never started"),
        Some(0),
        "{}",
        a.read("timing.log")
    );
    for (name, env) in RUNNERS {
        let env: Vec<(&'static str, String)> =
            env.iter().map(|(k, v)| (*k, v.to_string())).collect();
        let _speed = a.spawn(&a.build_only(), &a.t.path("cache"), &env, "speed.log");
        until(60, "cdo-speed neither waited nor built", || {
            !a.builds().is_empty()
                || a.read("speed.log")
                    .contains("cdo-speed: waiting for the CDO timing to end")
        });
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert_eq!(
            a.builds(),
            "",
            "{name}: cargo started under the timing: {}",
            a.read("speed.log")
        );
    }
}

/// ⟨TLS-298 r1⟩ `cdo-gate --summary=<run>` on a speed phase whose cdo-speed
/// refused (it could not take gate-release's build lock): the row says REFUSED with
/// cdo-speed's line, never HOST UNSTABLE or a speed failure; the gate still fails.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls298/proofs.md.
#[cfg(unix)]
#[test]
fn cdo_gate_summary_says_refused_for_a_refused_speed_run() {
    let run = tempfile::tempdir().unwrap();
    let dir = run.path();
    std::fs::write(dir.join("speed.status"), "2 5\n").unwrap();
    std::fs::write(
        dir.join("speed.log"),
        "    3 cdo-speed: REFUSED: build lock busy after 900 s (/x/.cdo-speed-build.lock), held by pid 7 (cwd /w)\n",
    )
    .unwrap();
    for p in [
        "program_resolve_harness",
        "lsp",
        "l4_summary_differential",
        "lib_cdo",
        "output_cdo",
    ] {
        std::fs::write(dir.join(format!("{p}.status")), "0 1\n").unwrap();
        std::fs::write(
            dir.join(format!("{p}.log")),
            "    1 test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n",
        )
        .unwrap();
    }
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(format!("--summary={}", dir.display()))
        .output()
        .expect("spawn bash scripts/cdo-gate --summary");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_ne!(out.status.code(), Some(0), "{text}");
    let row = text
        .lines()
        .find(|l| l.starts_with("cdo-gate:   speed "))
        .unwrap_or_else(|| panic!("no speed row: {text}"));
    let row = row.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        row.starts_with("cdo-gate: speed REFUSED (2) 5 s REFUSED: build lock busy after 900 s"),
        "{row}"
    );
    assert!(
        !text.contains("UNSTABLE") && !row.contains("FAIL"),
        "{text}"
    );
}

/// ⟨TLS-357⟩ The proof line this tree's `scripts/cdo-gate` writes from cdo-speed's
/// speed.json `json` (made a PASS with no test hooks: only its other fields are judged), or
/// "" when it writes none. Its own `record_speed_passed`, cut from the file as it is (never a
/// copied pattern), run in a throwaway git folder `dir` as on x86-64.
#[cfg(target_os = "linux")]
fn gate_proof_from(json: &str, dir: &std::path::Path) -> String {
    let src =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate")).unwrap();
    let start = src
        .find("\nrecord_speed_passed() {\n")
        .expect("record_speed_passed");
    let body = &src[start..];
    let func = &body[..body.find("\n}\n").expect("its end") + 3];
    let mut v: serde_json::Value = serde_json::from_str(json).unwrap();
    v["verdict"] = "PASS".into();
    v["test_hooks"] = serde_json::json!([]);
    std::fs::create_dir_all(dir.join("logs/speed")).unwrap();
    std::fs::write(dir.join("logs/speed/speed.json"), v.to_string()).unwrap();
    crate::git::run(dir, &["init", "-q"]);
    let tree = "e".repeat(40);
    let out = crate::clean_env::command("bash")
        .arg("-c")
        .arg(format!(
            "{func}\nspeed=1 arch=x86_64 psub_tree={tree} logs=logs repo=.\nrecord_speed_passed >&2\n\
             cat .git/speed-passed/{tree} 2>/dev/null || true\n"
        ))
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// Every path under `dir`, relative, sorted (an absent folder: none).
#[cfg(target_os = "linux")]
fn listing(dir: &std::path::Path) -> Vec<String> {
    fn walk(root: &std::path::Path, d: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            out.push(p.strip_prefix(root).unwrap().display().to_string());
            if p.is_dir() {
                walk(root, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// ⟨TLS-289⟩ A tooling test never meets the host's CDO timing. On 2026-12-10
/// `speed_warm_seeds_a_commit_from_its_trees_gate_binary`, run by a `ci-steps
/// test`, waited 16 min in `cdo-slot enter --wait` on the host's real timing:
/// `Throwaway::run` cleared the environment and set only the log, so cdo-slot
/// took its DEFAULT folder, the host's slot, while that timing waited on the
/// `ci-steps test` as a build.
///
/// Here the default is the host (review r1, sol and Fable): a Throwaway's
/// copies of cdo-speed and cdo-slot default to its own `default-slot` folder,
/// and a live, final timing holds that folder, as the host's real one was. The
/// incident's steps then run (the gate's `--build-only`, then `--warm` of HEAD)
/// while this test watches the folder (every 20 ms): any file in its `parked/`,
/// `queue/` or `entries/` (a waiter's ticket, a recorded entry) is red, and
/// after the run its listing must be unchanged and the timing still final. A
/// run that reached it waits at most `CDO_SLOT_ENTRY_WAIT_S` (2 s, given to
/// cdo-speed by the test, the backstop), so red comes in seconds; a step that
/// lost that limit with its environment is ended by `timeout 120` (review r2,
/// sol). Only the cdo-speed
/// steps run here: the cdo-slot tests start the repository's own cdo-slot
/// (its default is the host's real folder), each with its own slot folder,
/// and the source tripwire (`sleep_log_isolation`) is their guard.
///
/// Proof (2026-12-10, with Edit): `Throwaway::run` back to the incident's bare
/// clear with the log alone -> red in 3 s (an entry and a parked ticket in the
/// host's folder; the warm waited on "a host timing"); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_tests_see_no_host_timing() {
    let t = Throwaway::new();
    let host = t.path("default-slot");
    let slot = t.path("repo/scripts/cdo-slot");
    let timer = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(&mut std::process::Command::new("sleep"))
            .arg("600")
            .spawn()
            .unwrap(),
    );
    let tpid = timer.0.id().to_string();
    // The copies' default folder, named (a removed CDO_SLOT_DIR is the tripwire's).
    let take = crate::on_host(&mut crate::clean_env::command("bash"), "x86_64")
        .arg(&slot)
        .args([
            "acquire",
            "host",
            "a host timing",
            "--bind",
            &tpid,
            "--timed",
        ])
        .env("CDO_SLOT_DIR", &host)
        .env("CDO_SLOT_TIMED_GRACE_S", "0")
        .env("CLAUDE_CODE_SESSION_ID", "host")
        .output()
        .unwrap();
    assert!(take.status.success(), "{take:?}");
    let timed = || {
        let out = crate::clean_env::command("bash")
            .arg(&slot)
            .arg("status")
            .env("CDO_SLOT_DIR", &host)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains("timed by host since")
    };
    assert!(timed(), "precondition: the host timing runs in {host:?}");
    let before = listing(&host);

    let cache = t.path("cache");
    let extra = [("CDO_SLOT_ENTRY_WAIT_S", "2"), ("CDO_SLOT_POLL_S", "1")];
    // An independent watchdog (review r2, sol): a step whose child cleared its
    // environment, and with it the 2 s entry wait, cannot wait out the 600 s
    // timing; `timeout` ends the step's whole process group at 120 s.
    let bounded = |args: &[&str], ok: bool| {
        let mut cmd = crate::clean_env::command("timeout");
        cmd.args(["120", "python3"])
            .arg(t.path("repo/scripts/cdo-speed"))
            .args(args);
        t.run(cmd, &cache, ok, &extra)
    };
    let mut touched: Vec<String> = Vec::new();
    let (kept, (code, text)) = std::thread::scope(|sc| {
        let run = sc.spawn(|| {
            // `build_keeps`' step, under the watchdog.
            let (ws, base, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
            let (code, text) = bounded(
                &[
                    ws.to_str().unwrap(),
                    "--build-only",
                    "--base-exe",
                    base.to_str().unwrap(),
                    "--out",
                    out.to_str().unwrap(),
                ],
                true,
            );
            assert_eq!(code, Some(0), "{text}");
            let kept = text.contains("kept the working tree's binary");
            let head = t.git("repo", &["rev-parse", "HEAD"]);
            (kept, bounded(&["--warm", &head], false))
        });
        while !run.is_finished() {
            for p in listing(&host) {
                let waiting = ["parked/", "queue/", "entries/"]
                    .iter()
                    .any(|d| p.starts_with(d));
                if waiting && !touched.contains(&p) {
                    touched.push(p);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        run.join().unwrap()
    });
    assert!(
        touched.is_empty(),
        "a speed step reached the host's default slot: {touched:?}\n{text}"
    );
    assert_eq!(listing(&host), before, "the host's slot folder changed");
    assert!(kept, "precondition: the gate kept its binary");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("seeded from a gate's build"), "{text}");
    assert!(timed(), "the host timing ended under the test");
    drop(timer);
}

/// TLS-198: the base binary cache (`bin/`) is keyed by the commit AND every other
/// build input: the grammar commit (⟨TLS-357⟩ the one the commit names; the clone's
/// HEAD, folder and state are no input, rows 10, 11, 14) and the compilers (`rustc -vV`,
/// `cargo -V`, `cc --version`; here stubs, the first and last printing
/// `tools/<tool>.txt`). A build with more inputs (a build override, set even to
/// "", a Cargo config in `$CARGO_HOME` or above the build folder, a rustup
/// directory override, compilers
/// that changed during the build) is built for its run alone under `private/`,
/// and neither reads nor writes `bin/`. Keyed by the commit alone before, one
/// override build (a lower opt-level) left a slower base that every later gate
/// reused. The base goes through `cached_binary` (`--build-only --base HEAD`, the
/// head a given binary); the stub cargo builds `built`, or fails (so a run that
/// builds exits non-zero). One row per guard.
///
/// Planned mutations (one Edit each, this test alone; run on the next build
/// turn): `build_suffix` without `build_overrides` -> row 1 (rows 1 and 4 share
/// the one `d`); the truthiness test back in `build_overrides` -> row 2;
/// `$CARGO_HOME`'s files out of `build_overrides` -> row 6; rustc's probe a
/// fixed `echo` of the stub's text -> row 7; cc's likewise -> row 8;
/// `build_suffix` without `rustup_overrides` -> row 9; `grammar_rev` without its
/// `--show-toplevel` check -> row 10; a constant `-g` part -> row 3 (exact key);
/// `commit_inputs` reading the repo's folders, not the build folder's -> row 12;
/// no compiler re-check after the build -> row 13; the keyed build given the
/// live clone -> row 14; the never-mix stop removed -> row 15; the prune taking
/// every folder -> row 16; `--warm` without its no-key check -> row 17; the
/// probe folder without the commit's toolchain file -> row 3; the digest
/// without its length prefix -> row 3. Row 5 (no path in the key) rests on row
/// 3's exact key. Review r2: the archive build's target folder without its
/// `-r` part -> row 18 (one folder for both); the post-build recheck without
/// `build_overrides(src)` -> row 19 (cached); the seed key read again
/// (`commit_inputs(repo, sha)[2]` at the seed site) -> row 23 ("seed-B").
/// Review r3: the `drop_target()` after the copy dropped -> row 20 (target
/// folder stays); the one in the failed build's `if rejected:` dropped -> row
/// 21's cc case; `rustup_overrides(src) != []` out of the post-build check ->
/// row 22. Fable r3: the killed-build marker check skipped -> row 21b (`old.o`
/// stays); the never-mix stop's `drop_target()` dropped -> row 15.
#[cfg(target_os = "linux")]
#[test]
fn speed_bin_cache_is_keyed_by_build_inputs() {
    let t = Throwaway::new();
    let head = t.git("repo", &["rev-parse", "HEAD"]);
    let (ws, given, out) = (t.path("ws"), t.path("base-alsem"), t.path("out"));
    let base_build = |cache: &std::path::Path, ok: bool, extra: &[(&str, &str)]| {
        t.speed(
            &[
                ws.to_str().unwrap(),
                "--build-only",
                "--base",
                &head,
                "--head-exe",
                given.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
            cache,
            ok,
            extra,
        )
    };
    let entries = |cache: &std::path::Path, sub: &str| {
        std::fs::read_dir(cache.join(sub)).map_or(0, |d| d.count())
    };
    let builds = "building alsem (once per commit)";

    // 1. An override build (a lower opt-level) is not cached; a normal run builds.
    let c = t.path("cache-override");
    let (code, text) = base_build(&c, true, &[("CARGO_PROFILE_RELEASE_FAST_OPT_LEVEL", "1")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("building for this run only"), "{text}");
    assert_eq!(
        entries(&c, "bin"),
        0,
        "an override build was cached: {text}"
    );
    assert_eq!(entries(&c, "private"), 1, "{text}");
    let (code, text) = base_build(&c, false, &[]);
    assert_ne!(
        code,
        Some(0),
        "a normal run reused the override build: {text}"
    );
    assert!(text.contains(builds), "{text}");

    let private = "building alsem (for this run only)";
    let write = |rel: &str, text: &str| std::fs::write(t.path(rel), text).unwrap();

    // 2. An override set to "" is an override (`RUSTFLAGS=` drops configured flags).
    let c = t.path("cache-empty");
    let (code, text) = base_build(&c, true, &[("RUSTFLAGS", "")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(private) && text.contains("RUSTFLAGS"),
        "{text}"
    );
    assert_eq!(
        entries(&c, "bin"),
        0,
        "an empty override was cached: {text}"
    );

    // 3. A normal build is cached under commit + grammar + compilers, and reused.
    let c = t.path("cache-normal");
    let (code, text) = base_build(&c, true, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(std::fs::read(t.bin(&c).join("alsem")).unwrap(), built());
    let (code, text) = base_build(&c, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("cached binary"), "{text}");

    // 4. An override run does not READ that normal entry either: it builds.
    let (code, text) = base_build(&c, false, &[("CARGO_PROFILE_RELEASE_FAST_OPT_LEVEL", "1")]);
    assert_ne!(code, Some(0), "an override run read bin/: {text}");
    assert!(text.contains(private), "{text}");

    // 5. Another clone of the same grammar commit (merge-and-push's warm and a
    // landing's LAND_GRAMMAR): the same entry; the key names the commit, never
    // the path.
    let g2 = t.path("grammar2");
    t.git(
        ".",
        &[
            "clone",
            "-q",
            t.path("grammar").to_str().unwrap(),
            g2.to_str().unwrap(),
        ],
    );
    let (code, text) = base_build(&c, false, &[("TREE_SITTER_AL_PATH", g2.to_str().unwrap())]);
    assert_eq!(code, Some(0), "a second clone of one commit missed: {text}");
    assert!(text.contains("cached binary"), "{text}");

    // 6. A user Cargo config: never keyed by its bytes, private (it can name
    // files outside itself).
    std::fs::create_dir_all(t.path("home/.cargo")).unwrap();
    write(
        "home/.cargo/config.toml",
        "[profile.release-fast]\nopt-level = 1\n",
    );
    let (code, text) = base_build(&c, false, &[]);
    assert_ne!(code, Some(0), "a Cargo config read bin/: {text}");
    assert!(
        text.contains(private) && text.contains("home/.cargo/config.toml"),
        "{text}"
    );
    std::fs::remove_dir_all(t.path("home/.cargo")).unwrap();

    // 7. Another rustc: not that build's binary.
    write("tools/rustc.txt", "rustc 1.97.0 (stub)\n");
    let (code, text) = base_build(&c, false, &[]);
    assert_ne!(code, Some(0), "another rustc reused the entry: {text}");
    assert!(text.contains(builds), "{text}");
    write("tools/rustc.txt", "rustc 1.96.0 (stub)\n");

    // 8. Another C compiler (the grammar's parser): not that build's binary.
    write("tools/cc.txt", "cc (stub) 15\n");
    let (code, text) = base_build(&c, false, &[]);
    assert_ne!(code, Some(0), "another cc reused the entry: {text}");
    assert!(text.contains(builds), "{text}");
    write("tools/cc.txt", "cc (stub) 14\n");

    // 9. A rustup directory override on a folder above the build folder:
    // private; one on another folder changes nothing.
    write(
        "tools/rustup.txt",
        &format!("{}\tnightly-x86_64-unknown-linux-gnu\n", c.display()),
    );
    let (code, text) = base_build(&c, false, &[]);
    assert_ne!(code, Some(0), "a rustup override read bin/: {text}");
    assert!(text.contains(private), "{text}");
    write(
        "tools/rustup.txt",
        "/elsewhere\tnightly-x86_64-unknown-linux-gnu\n",
    );
    let (code, text) = base_build(&c, false, &[]);
    assert_eq!(code, Some(0), "an unrelated rustup override: {text}");
    write("tools/rustup.txt", "no overrides\n");

    // 10. ⟨TLS-357⟩ A grammar folder inside the clone, not its root: only the clone's
    // objects are read (the commit the revision names, from a snapshot), so it is keyed.
    std::fs::create_dir_all(t.path("grammar/sub")).unwrap();
    write("grammar/sub/b.txt", "x\n");
    t.commit("grammar");
    let c10 = t.path("cache-sub");
    let sub = t.path("grammar/sub");
    let (code, text) = base_build(
        &c10,
        true,
        &[("TREE_SITTER_AL_PATH", sub.to_str().unwrap())],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains(private), "{text}");
    assert_eq!(entries(&c10, "bin"), 1, "{text}");

    // 11. ⟨TLS-357⟩ The clone moved to a new commit (row 10 made one): the revision
    // still names its grammar, so the entry is still that build's binary.
    let (code, text) = base_build(&c, false, &[]);
    assert_eq!(code, Some(0), "a moved clone missed the entry: {text}");
    assert!(text.contains("cached binary"), "{text}");

    // 12. A Cargo config above the cache's build folder (cargo reads it there),
    // not above the repo.
    let c = t.path("nest/cache");
    std::fs::create_dir_all(t.path("nest/.cargo")).unwrap();
    write(
        "nest/.cargo/config.toml",
        "[profile.release-fast]\nopt-level = 1\n",
    );
    let (code, text) = base_build(&c, true, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("nest/.cargo/config.toml"), "{text}");
    assert_eq!(entries(&c, "bin"), 0, "{text}");

    // 13. The compilers changed during the build: not cached.
    let c = t.path("cache-during");
    let rustc = t.path("tools/rustc.txt");
    let (code, text) = base_build(&c, true, &[("EDIT_DURING_BUILD", rustc.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("the build's inputs changed during the build"),
        "{text}"
    );
    assert_eq!(entries(&c, "bin"), 0, "{text}");
    write("tools/rustc.txt", "rustc 1.96.0 (stub)\n");

    // 14. The grammar clone edited during the build: the build read the commit's
    // snapshot, `<cache>/grammar/<rev>`, so the binary is that commit's and
    // is cached.
    let c = t.path("cache-snapshot");
    // ⟨TLS-357⟩ The commit the revision names (the clone's HEAD moved on in row 10).
    let named = t.named_grammar("HEAD");
    let (a, seen) = (t.path("grammar/a.txt"), t.path("seen"));
    let (code, text) = base_build(
        &c,
        true,
        &[
            ("EDIT_DURING_BUILD", a.to_str().unwrap()),
            ("SEEN", seen.to_str().unwrap()),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let snap = c.join("grammar").join(&named);
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap().trim(),
        snap.to_str().unwrap(),
        "the build was not given the snapshot"
    );
    // The commit's text, not the clone's edited one.
    assert_eq!(
        std::fs::read_to_string(snap.join("a.txt")).unwrap(),
        "one\n"
    );
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "one\n# edit\n",
        "precondition: the clone was edited during the build"
    );
    t.git("grammar", &["checkout", "-q", "--", "a.txt"]);
    assert_eq!(std::fs::read(t.bin(&c).join("alsem")).unwrap(), built());

    // 15. Never mix: alsem cached, aldump built while the compilers changed ->
    // the run stops, nothing is added to the folder.
    let c = t.path("cache-mix");
    assert_eq!(base_build(&c, true, &[]).0, Some(0));
    let (code, text) =
        t.cached_with_aldump(&c, true, &[("EDIT_DURING_BUILD", rustc.to_str().unwrap())]);
    assert_ne!(code, Some(0), "{text}");
    assert!(text.contains("the build's inputs changed while"), "{text}");
    write("tools/rustc.txt", "rustc 1.96.0 (stub)\n");
    assert!(t.bin(&c).join("alsem").exists(), "{text}");
    assert!(!t.bin(&c).join("aldump").exists(), "{text}");
    // ⟨TLS-308⟩ Reset, not deleted: its outputs gone, cargo's lock files kept.
    let rf = c
        .join("build")
        .join(format!("target{}", t.rid()))
        .join("release-fast");
    assert!(
        !rf.join("alsem").exists() && rf.join(".cargo-lock").exists(),
        "the never-mix stop kept its target folder's outputs: {text}"
    );

    // 16. `private/`'s prune takes folders older than a day, never a newer one.
    let c = t.path("cache-prune");
    for f in ["private/old-x", "private/new-x"] {
        std::fs::create_dir_all(c.join(f)).unwrap();
    }
    let touched = std::process::Command::new("touch")
        .args(["-d", "2 days ago"])
        .arg(c.join("private/old-x"))
        .status()
        .unwrap();
    assert!(touched.success());
    let (code, text) = base_build(&c, true, &[("RUSTFLAGS", "-Copt-level=1")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!c.join("private/old-x").exists(), "a day-old folder stayed");
    assert!(c.join("private/new-x").exists(), "a new folder was pruned");

    // 17. `--warm` under an override: nothing warmed, nothing built.
    let c = t.path("cache-warm");
    let (code, text) = t.speed(
        &["--warm", &head],
        &c,
        false,
        &[("RUSTFLAGS", "-Copt-level=1")],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("nothing warmed"), "{text}");
    assert_eq!(entries(&c, "bin"), 0, "{text}");

    // 18. Each compilers identity builds in its own target folder (cargo and
    // cc-rs do not rebuild the grammar's C library when `cc` changes).
    let c = t.path("cache-target");
    let r14 = t.rid();
    assert_eq!(base_build(&c, true, &[]).0, Some(0));
    write("tools/cc.txt", "cc (stub) 15\n");
    let r15 = t.rid();
    let (code, text) = base_build(&c, true, &[]);
    assert_eq!(code, Some(0), "{text}");
    write("tools/cc.txt", "cc (stub) 14\n");
    assert_ne!(r14, r15, "precondition: cc moved the key");
    for r in [&r14, &r15] {
        assert!(
            c.join("build")
                .join(format!("target{r}"))
                .join("release-fast/alsem")
                .exists(),
            "no target folder for {r}: {text}"
        );
    }

    // 19. A Cargo config that appears in `$CARGO_HOME` during the build: the
    // inputs are read again after it, so the binary is private.
    let c = t.path("cache-config-during");
    std::fs::create_dir_all(t.path("home/.cargo")).unwrap();
    let cfg = t.path("home/.cargo/config.toml");
    let (code, text) = base_build(&c, true, &[("EDIT_DURING_BUILD", cfg.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{text}");
    assert!(cfg.exists(), "precondition: the build wrote the config");
    assert!(
        text.contains("the build's inputs changed during the build"),
        "{text}"
    );
    assert!(!t.bin(&c).join("alsem").exists(), "{text}");
    assert_eq!(entries(&c, "private"), 1, "{text}");
    std::fs::remove_dir_all(t.path("home/.cargo")).unwrap();

    // 20. cc changed during a keyed build: private, and the key's target folder
    // (now holding the other compiler's C code) is removed (review r3, sol).
    let c = t.path("cache-cc-during");
    let r = t.rid();
    let cc = t.path("tools/cc.txt");
    let (code, text) = base_build(&c, true, &[("EDIT_DURING_BUILD", cc.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{text}");
    write("tools/cc.txt", "cc (stub) 14\n");
    assert!(
        text.contains("the build's inputs changed during the build"),
        "{text}"
    );
    assert_eq!(entries(&c, "bin"), 0, "{text}");
    // ⟨TLS-308⟩ Reset, not deleted: its outputs gone, cargo's lock files kept.
    let rf = c
        .join("build")
        .join(format!("target{r}"))
        .join("release-fast");
    assert!(
        !rf.join("alsem").exists() && rf.join(".cargo-lock").exists(),
        "a rejected build kept its target folder's outputs: {text}"
    );

    // 21. A failed keyed build (the failing stub cargo leaves a target folder, as
    // a real failed build does): an ordinary failure keeps the warm folder, with
    // no building marker left; one whose cc changed during it drops the folder.
    let c = t.path("cache-failed");
    let target = c.join("build").join(format!("target{}", t.rid()));
    let (code, text) = base_build(&c, false, &[]);
    assert_ne!(code, Some(0), "{text}");
    assert!(text.contains(builds), "{text}");
    assert!(
        target.join("release-fast").exists(),
        "an ordinary failure dropped the warm folder: {text}"
    );
    assert!(
        !target.join(".cdo-speed-building").exists(),
        "a handled failure left the marker: {text}"
    );
    // ⟨TLS-308⟩ The folder is reset, not deleted: an output in it is gone, cargo's
    // lock files stay.
    let old = target.join("release-fast/old.o");
    std::fs::write(&old, "x").unwrap();
    let (code, text) = base_build(&c, false, &[("EDIT_DURING_BUILD", cc.to_str().unwrap())]);
    write("tools/cc.txt", "cc (stub) 14\n");
    assert_ne!(code, Some(0), "{text}");
    assert!(
        !old.exists() && target.join("release-fast/.cargo-lock").exists(),
        "a failed build whose cc changed kept its target folder's outputs: {text}"
    );

    // 21b. A building marker left by a killed run: the folder is dropped before
    // the next build (review r3, Fable).
    let c = t.path("cache-killed");
    let target = c.join("build").join(format!("target{}", t.rid()));
    std::fs::create_dir_all(target.join("release-fast")).unwrap();
    std::fs::write(target.join("release-fast/old.o"), "x").unwrap();
    // ⟨TLS-308⟩ Marked this boot, so only the killed-build marker resets it.
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    std::fs::write(target.join("release-fast/.target-heal-boot"), &boot).unwrap();
    std::fs::write(target.join(".cdo-speed-building"), "").unwrap();
    let (code, text) = base_build(&c, true, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        !target.join("release-fast/old.o").exists(),
        "a killed build's folder was reused: {text}"
    );
    assert!(!target.join(".cdo-speed-building").exists(), "{text}");
    assert_eq!(std::fs::read(t.bin(&c).join("alsem")).unwrap(), built());

    // 21c. ⟨TLS-308⟩ A use pin: a keyed folder marked this boot with an empty rlib
    // in it (a crash's output) is reset before the base build. Proof (Edit,
    // reverted; proofs.md): `cached_binary`'s `heal_folder` call removed -> red.
    let c = t.path("cache-empty-output");
    let target = c.join("build").join(format!("target{}", t.rid()));
    let rlib = target.join("release-fast/deps/libz-1.rlib");
    std::fs::create_dir_all(rlib.parent().unwrap()).unwrap();
    std::fs::write(&rlib, b"").unwrap();
    std::fs::write(target.join("release-fast/.target-heal-boot"), &boot).unwrap();
    let (code, text) = base_build(&c, true, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!rlib.exists(), "built on an empty output: {text}");

    // 22. A rustup directory override on the build folder that appears during
    // the build: private, target folder removed.
    let c = t.path("cache-rustup-during");
    write(
        "tools/rustup-late.txt",
        &format!("{}\tnightly-x86_64-unknown-linux-gnu\n", c.display()),
    );
    let armed = t.path("tools/rustup-armed");
    let (code, text) = base_build(&c, true, &[("EDIT_DURING_BUILD", armed.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{text}");
    assert!(armed.exists(), "precondition: the build armed the override");
    std::fs::remove_file(&armed).unwrap();
    assert!(
        text.contains("the build's inputs changed during the build"),
        "{text}"
    );
    assert_eq!(entries(&c, "bin"), 0, "{text}");
    // ⟨TLS-308⟩ Reset, not deleted.
    let rf = c
        .join("build")
        .join(format!("target{}", t.rid()))
        .join("release-fast");
    assert!(
        !rf.join("alsem").exists() && rf.join(".cargo-lock").exists(),
        "{text}"
    );

    // 23. The inputs are read once (review r2, Fable): a rustc that answers A on
    // its first call and B after. Seeds for both keys, no build (failing cargo):
    // the `-r<A>` folder gets the `-r<A>` seed.
    let c = t.path("cache-once");
    let mut seeds = Vec::new();
    for v in ["A", "B"] {
        write("tools/rustc.txt", &format!("rustc {v}\n"));
        let key = t.key();
        let seed = c.join("trees").join(&key);
        std::fs::create_dir_all(&seed).unwrap();
        write_elf(&seed.join("alsem"), &format!("seed-{v}"));
        keep_digest(&seed.join("alsem"));
        // ⟨TLS-377⟩ A seed carries the git tree it was built from, as the keep writes it.
        let tree = t.git("repo", &["rev-parse", "HEAD^{tree}"]);
        std::fs::write(seed.join("tree"), format!("{tree}\n")).unwrap();
        seeds.push(t.bin(&c));
    }
    write(
        "tools/rustc",
        "#!/bin/sh\nd=\"$(dirname \"$0\")\"\nif [ -e \"$d/flip\" ]; then echo 'rustc B'; \
         else : > \"$d/flip\"; echo 'rustc A'; fi\ncat rust-toolchain.toml 2>/dev/null || true\n",
    );
    let (code, text) = base_build(&c, false, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("seeded from a gate's build"), "{text}");
    assert_eq!(
        std::fs::read(seeds[0].join("alsem")).unwrap(),
        crate::elf_stub::stub("seed-A"),
        "the seed was looked up under a second read of the inputs: {text}"
    );
}

/// TLS-36: beside the impact phase, lane 2 is pinned by core type, read from a
/// fake host: the CPU mask (`CDO_GATE_PROC_STATUS` for `/proc/self/status`) and
/// sysfs (`CDO_GATE_SYS_CPU`: `online` and each CPU's `cpuinfo_max_freq`).
/// - The host is a Core Ultra 9 185H as server1: CPUs 0-11 performance
///   (4.8-5.1 GHz), 12-19 efficiency (3.8), 20-21 low-power (2.5).
/// - The default takes every efficiency core (12-19); a count the last N
///   non-low-power CPUs (`08` is eight); a list as given; 0 none.
/// - Offline CPUs are left out. A CPU with no efficiency cores falls back to
///   the last 6, and there is no pin when the impact phase would keep fewer
///   than 8.
///
/// Mutations (2026-11-13): the low-power cut dropped (`mhz < 0.7 * top` never
/// true) -> the default takes 12-21 (the low-power cores too) and fails; the
/// efficiency band's upper edge dropped (every core counts as efficiency) ->
/// the impact phase would keep fewer than 8, no pin, and the default fails.
#[cfg(target_os = "linux")]
#[test]
fn cdo_gate_pins_lane_two_by_core_type() {
    // Without taskset the gate pins nothing (review r2, Opus): nothing to test.
    let has_taskset = crate::clean_env::command("sh")
        .args(["-c", "command -v taskset"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_taskset {
        eprintln!("cdo_gate_pins_lane_two_by_core_type: skipped, no taskset");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("meminfo"), "MemAvailable: 62914560 kB\n").unwrap();
    std::fs::write(dir.path().join("memory.max"), "max\n").unwrap();
    // A fake host: (CPU, max kHz) for each CPU, online list, CPU mask.
    let host = |name: &str, cpus: &[(u32, u32)], online: &str, mask: &str| {
        let sys = dir.path().join(name);
        for &(c, khz) in cpus {
            let f = sys.join(format!("cpu{c}/cpufreq"));
            std::fs::create_dir_all(&f).unwrap();
            std::fs::write(f.join("cpuinfo_max_freq"), format!("{khz}\n")).unwrap();
        }
        std::fs::write(sys.join("online"), format!("{online}\n")).unwrap();
        std::fs::write(
            sys.join("status"),
            format!("Name:\tbash\nCpus_allowed_list:\t{mask}\n"),
        )
        .unwrap();
        sys
    };
    let layout = |sys: &std::path::Path, want: Option<&str>| {
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg("--layout")
            .env("CDO_GATE_MEMINFO", dir.path().join("meminfo"))
            .env("CDO_GATE_CGROUP", dir.path())
            .env("CDO_GATE_LAYOUT", "parallel")
            .env("CDO_GATE_PROC_STATUS", sys.join("status"))
            .env("CDO_GATE_SYS_CPU", sys);
        if let Some(w) = want {
            cmd.env("CDO_GATE_LANE2_CPUS", w);
        }
        let out = cmd.output().expect("spawn bash scripts/cdo-gate --layout");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let check = |sys: &std::path::Path, want: Option<&str>, cpus: &str| {
        let got = layout(sys, want);
        assert!(
            got.contains(&format!("lane 2 on CPUs {cpus} ")),
            "{want:?}: want CPUs {cpus}, got {got}"
        );
    };
    let ultra: Vec<(u32, u32)> = (0..22)
        .map(|c| {
            let khz = match c {
                0 | 5..=11 => 4_800_000,
                1..=4 => 5_100_000,
                12..=19 => 3_800_000,
                _ => 2_500_000,
            };
            (c, khz)
        })
        .collect();
    let server1 = host("server1", &ultra, "0-21", "0-21");
    check(&server1, None, "12,13,14,15,16,17,18,19");
    check(&server1, Some("6"), "14,15,16,17,18,19");
    check(&server1, Some("08"), "12,13,14,15,16,17,18,19");
    check(&server1, Some("2-5"), "2-5");
    check(&server1, Some("0"), "any");
    // CPUs 18-21 offline: the efficiency cores left are 12-17.
    let offline = host("offline", &ultra, "0-17", "0-21");
    check(&offline, None, "12,13,14,15,16,17");
    // No efficiency cores: the last 6; too few CPUs: no pin.
    let even: Vec<(u32, u32)> = (0..22).map(|c| (c, 4_800_000)).collect();
    check(
        &host("even", &even, "0-21", "0-21"),
        None,
        "16,17,18,19,20,21",
    );
    let small: Vec<(u32, u32)> = (0..10).map(|c| (c, 4_800_000)).collect();
    check(&host("small", &small, "0-9", "0-9"), None, "any");
}

/// TLS-36: every lane 2 command runs with the pin (`"${lane2_pin[@]}"`): the
/// harness, lsp and l4 phases and both of lib_cdo's runs. The pin decided in
/// `plan_layout` would otherwise not reach a phase that forgot it.
///
/// Mutation (2026-11-13): `"${lane2_pin[@]}"` dropped from `phase_lsp` ->
/// named here.
#[test]
fn cdo_gate_runs_every_lane_two_command_pinned() {
    let script = include_str!("../../scripts/cdo-gate");
    let body = |head: &str| {
        let start = script
            .find(head)
            .unwrap_or_else(|| panic!("scripts/cdo-gate has no `{head}`"));
        let rest = &script[start..];
        &rest[..rest.find("\n}").expect("a function's end")]
    };
    for (f, runs) in [
        ("phase_harness() {", 1),
        ("phase_lsp() {", 1),
        ("phase_l4() {", 1),
        ("lib_tests() {", 2),
    ] {
        let b = body(f);
        // A `--list` (lib_tests' listing of the phase's tests) runs no test.
        assert_eq!(
            b.lines()
                .filter(|l| l.contains("cargo test") && !l.contains("--list"))
                .count(),
            runs,
            "`{f}`: the cargo runs this test knows"
        );
        assert_eq!(
            b.matches("\"${lane2_pin[@]}\"").count(),
            runs,
            "`{f}`: every cargo run must carry \"${{lane2_pin[@]}}\""
        );
    }
}

/// TLS-36: lib_cdo's long-test run must account for every long test by name.
/// A long test renamed to a longer name (`..._v2`) would match no `--exact`
/// name and still be skipped by the second run's substring `--skip`, so it
/// would run nowhere (review r1, sol and Opus). `lib_tests` from the script,
/// with a stub `cargo` that reports how many tests the long run found.
///
/// Mutations (2026-11-13): `lib_tests` without its count check -> the run that
/// finds 4 of 5 passes, and the assert fails; without its listing check (the
/// `orphans`) -> the sibling `cdo_crossing_census_v2` passes unrun, and the
/// assert fails; a failed listing not returning -> it reads as "no orphans",
/// the phase passes, and the assert fails.
#[cfg(unix)]
#[test]
fn lib_cdo_fails_when_a_long_test_is_not_found_by_name() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("cargo"),
        // `--list`: one plain test, and (`SIBLING`) a test whose name holds a
        // long test's; else a run's result line.
        "#!/bin/sh\nif echo \"$*\" | grep -q -- --list; then\n\
         [ -n \"$LIST_FAILS\" ] && { echo 'error: could not compile'; exit 101; }\n\
         echo 'snapshot::snapshot::tests::builds_snapshot_over_cdo_workspace: test'\n\
         [ -n \"$SIBLING\" ] && echo 'engine::l5::digest::wave2_index_tests::cdo_crossing_census_v2: test'\n\
         exit 0\nfi\n\
         if echo \"$*\" | grep -q -- --exact; then n=${LONG_FOUND:-5}; else n=12; fi\n\
         echo \"test result: ok. $n passed; 0 failed; 0 ignored; 0 measured; 3300 filtered out; finished in 1.00s\"\n",
    )
    .unwrap();
    std::fs::set_permissions(
        dir.path().join("cargo"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    // `extra`: "", "SIBLING" (the listing names a sibling) or "LIST_FAILS".
    let run = |found: &str, extra: &str| {
        let out = crate::clean_env::command("bash")
            .arg("-c")
            .arg(concat!(
                "logs=\"$1\"; profile=(); lane2_nice=(); lane2_pin=(); lib_threads=2; ",
                // The build check before the second run (⟨TLS-524⟩, tested in skip_proven.rs).
                "phase_fresh() { :; }; ",
                "source <(sed -n '/^lib_long_tests=(/,/^)/p; /^lib_tests()/,/^}/p' \"$2\"); ",
                "lib_tests"
            ))
            .arg("bash")
            .arg(dir.path())
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .env("HOME", dir.path())
            .env("LONG_FOUND", found)
            .env("SIBLING", if extra == "SIBLING" { "1" } else { "" })
            .env("LIST_FAILS", if extra == "LIST_FAILS" { "1" } else { "" })
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    dir.path().display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .output()
            .expect("spawn bash");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (code, text) = run("5", "");
    assert_eq!(code, Some(0), "precondition, all five found: {text}");
    let (code, text) = run("4", "");
    assert_ne!(code, Some(0), "4 of 5 long tests found must fail: {text}");
    assert!(text.contains("found 4 of 5"), "{text}");
    // A sibling added beside a long test (review r2, sol): the long run still
    // finds 5, but the second run's substring --skip would drop the sibling.
    let (code, text) = run("5", "SIBLING");
    assert_ne!(code, Some(0), "a test in neither run must fail: {text}");
    assert!(text.contains("cdo_crossing_census_v2"), "{text}");
    // A listing that fails says nothing about siblings (review r3, sol).
    let (code, text) = run("5", "LIST_FAILS");
    assert_ne!(code, Some(0), "a failed listing must fail: {text}");
    assert!(text.contains("could not list"), "{text}");
}

/// TLS-36: serial is the default, even with every byte of memory free; the
/// parallel layout only when `CDO_GATE_LAYOUT=parallel` asks. Measured on
/// server1 on one tree back to back: parallel took x1.29 the time of serial.
///
/// Mutation (2026-11-13): `plan_layout` without its `CDO_GATE_LAYOUT` check
/// -> plenty of memory gives "parallel:" and the assert fails.
#[cfg(unix)]
#[test]
fn cdo_gate_is_serial_unless_parallel_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("meminfo"), "MemAvailable: 94371840 kB\n").unwrap();
    std::fs::write(dir.path().join("memory.max"), "max\n").unwrap();
    let layout = |asked: Option<&str>| {
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg("--layout")
            .env("CDO_GATE_MEMINFO", dir.path().join("meminfo"))
            .env("CDO_GATE_CGROUP", dir.path());
        if let Some(a) = asked {
            cmd.env("CDO_GATE_LAYOUT", a);
        }
        let out = cmd.output().expect("spawn bash scripts/cdo-gate --layout");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let got = layout(None);
    assert!(
        got.starts_with("sequential:") && got.contains("the default"),
        "{got}"
    );
    let got = layout(Some("parallel"));
    assert!(got.starts_with("parallel:"), "{got}");
    let got = layout(Some("Parallel")); // only the exact word asks
    assert!(got.starts_with("sequential:"), "{got}");
}

/// ⟨TLS-240, sol r1 P2⟩ CI runs every step of `ci-steps all`'s step loop
/// (TLS-230: the CI run equals the local gate), and the `lint-macos` job runs
/// `clippy-shipped` on macOS, each after the setup it needs. ci.yml is parsed,
/// and only the command lines of steps' `run:` blocks count (sol r2: never a
/// comment or another field's text).
///
/// Proof (2026-12-06, with Edit): ci.yml's `scripts/ci-steps clippy-windows`
/// line removed -> red; restored -> green. The release job's perf-bounds step
/// made `run: true # scripts/ci-steps perf-bounds` (the text left in a comment)
/// -> red; restored -> green. `rustup target add ...` made
/// `true # rustup target add ...` -> red; restored -> green.
#[test]
fn ci_yml_runs_every_step_of_ci_steps_all() {
    let root = env!("CARGO_MANIFEST_DIR");
    let steps = std::fs::read_to_string(format!("{root}/scripts/ci-steps")).unwrap();
    let workflow = |name: &str| -> serde_yaml::Value {
        serde_yaml::from_str(
            &std::fs::read_to_string(format!("{root}/.github/workflows/{name}")).unwrap(),
        )
        .unwrap()
    };
    let ci = workflow("ci.yml");
    // ⟨TLS-412⟩ The suite's jobs (test-build, test-shard, suite-join) live in the reusable
    // suite.yml, which ci.yml's `suite` job calls (and gate.yml too).
    assert_eq!(
        ci["jobs"]["suite"]["uses"].as_str(),
        Some("./.github/workflows/suite.yml"),
        "ci.yml's suite job"
    );
    let suite = workflow("suite.yml");
    // One job's steps' run blocks, each as its command lines (comments and blanks dropped).
    // A job that calls a workflow (`uses:`) has no steps of its own: none.
    let runs_in = |wf: &serde_yaml::Value, job: &str| -> Vec<Vec<String>> {
        let j = &wf["jobs"][job];
        assert!(j.is_mapping(), "no job `{job}`");
        j["steps"]
            .as_sequence()
            .map(|s| s.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|s| s["run"].as_str())
            .map(|r| {
                r.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .map(String::from)
                    .collect()
            })
            .collect()
    };
    let runs = |job: &str| runs_in(&ci, job);
    // ⟨TLS-375⟩ The old `test` job's steps now run in several jobs beside each other
    // (`test` is only their join), so a step counts in any job.
    let jobs: Vec<String> = ci["jobs"]
        .as_mapping()
        .expect("ci.yml's jobs")
        .keys()
        .map(|k| k.as_str().unwrap().to_string())
        .collect();
    let test_runs: Vec<Vec<String>> = jobs.iter().flat_map(|j| runs(j.as_str())).collect();
    // `all`'s loop list is the first `pre=(fmt ...)` after its `all | untimed)` label
    // (task modes have their own; TLS-294: `untimed` then takes a shorter list).
    let list = steps
        .lines()
        .skip_while(|l| l.trim() != "all | untimed)")
        .find_map(|l| l.trim().strip_prefix("pre=(fmt "))
        .and_then(|l| l.strip_suffix(")"))
        .expect("all's step loop");
    // The run block holding `scripts/ci-steps <step>` as a command line, if any.
    let block = |runs: &[Vec<String>], step: &str| -> Option<Vec<String>> {
        let cmd = format!("scripts/ci-steps {step}");
        runs.iter().find(|r| r.contains(&cmd)).cloned()
    };
    for s in std::iter::once("fmt").chain(list.split_whitespace()) {
        assert!(
            block(&test_runs, s).is_some(),
            "ci.yml's test job never runs `scripts/ci-steps {s}`"
        );
    }
    // `all`'s steps after the loop (Fable r3): its test, and the release build with
    // perf bounds, which CI runs in its own `release` job. ⟨TLS-375⟩ `ci-steps test`'s
    // commands, split: the suite built once into an archive and the doc-tests in
    // `test-build`, the archive run in parts in `test-shard`, and `test` the join of
    // every job that holds a step. ⟨TLS-412⟩ Those two jobs and their join (suite-join)
    // are suite.yml's; ci.yml's `test` needs its `suite` job, which fails when they do.
    let srun = |job: &str| runs_in(&suite, job);
    let has = |job: &str, line: &str| srun(job).iter().any(|r| r.iter().any(|l| l == line));
    assert!(
        has(
            "test-build",
            "cargo nextest archive --workspace --archive-file nextest.tar.zst"
        ),
        "{:?}",
        srun("test-build")
    );
    assert!(has("test-build", "cargo test --workspace --doc"));
    let shard = srun("test-shard").concat().join(" ");
    for need in [
        "cargo nextest run --archive-file nextest.tar.zst",
        "--partition count:",
    ] {
        assert!(shard.contains(need), "{need}: {shard}");
    }
    let needs_of = |wf: &serde_yaml::Value, job: &str| -> Vec<String> {
        wf["jobs"][job]["needs"]
            .as_sequence()
            .unwrap_or_else(|| panic!("job {job}'s needs"))
            .iter()
            .filter_map(|n| n.as_str().map(String::from))
            .collect()
    };
    let needs = needs_of(&ci, "test");
    for j in ["lint", "lint-windows", "suite"] {
        assert!(
            needs.iter().any(|n| n == j),
            "test does not need {j}: {needs:?}"
        );
    }
    let joined = needs_of(&suite, "suite-join");
    for j in ["test-build", "test-shard"] {
        assert!(
            joined.iter().any(|n| n == j),
            "suite-join does not need {j}: {joined:?}"
        );
    }
    assert_eq!(suite["jobs"]["suite-join"]["if"].as_str(), Some("always()"));
    assert_eq!(ci["jobs"]["test"]["if"].as_str(), Some("always()"));
    let release_runs = runs("release");
    for s in ["build", "perf-bounds"] {
        assert!(block(&release_runs, s).is_some(), "{s}: {release_runs:?}");
    }
    // The Windows lint installs its target and MinGW before it runs. Whole lines,
    // so text in an inline comment never counts (sol r3).
    let win = block(&test_runs, "clippy-windows").unwrap();
    let at = |b: &[String], what: &str| b.iter().position(|l| l == what);
    let lint = at(&win, "scripts/ci-steps clippy-windows").unwrap();
    for need in [
        "sudo apt-get update -q",
        "sudo apt-get install -y -q -o Dir::Cache::archives=\"$HOME/mingw-debs\" gcc-mingw-w64-x86-64-posix",
        "rustup target add x86_64-pc-windows-gnu",
    ] {
        assert!(at(&win, need).is_some_and(|i| i < lint), "{need}: {win:?}");
    }
    // lint-macos runs on macOS, with Homebrew's bash first on PATH, before the lint.
    assert_eq!(
        ci["jobs"]["lint-macos"]["runs-on"].as_str(),
        Some("macos-latest")
    );
    let mac = runs("lint-macos");
    let lint = mac
        .iter()
        .position(|r| r.contains(&"scripts/ci-steps clippy-shipped".to_string()))
        .expect("lint-macos runs `scripts/ci-steps clippy-shipped`");
    let bash = mac.iter().position(|r| {
        at(r, "brew install bash").is_some()
            && at(r, r#"echo "$(brew --prefix)/bin" >> "$GITHUB_PATH""#).is_some()
    });
    assert!(bash.is_some_and(|i| i < lint), "{mac:?}");
}

/// TLS-71, TLS-230: `ci-steps all` runs the gate-env check
/// (`scripts/gate-env`; the retired agentflow suite held it until TLS-230) and
/// gate-inert, and fails when either fails. Run in a temp repo with `cargo`
/// and the helper scripts stubbed, so only the step wiring is under test.
///
/// Mutation (2026-11-15, on the agentflow step): the step taken out of `all`'s
/// step loop -> the red step gives exit 0 and the test fails. Again 2026-12-04
/// on the TLS-230 form, with Edit: `gate-env` taken out of `all`'s step loop ->
/// FAILED; restored -> passed.
///
/// TLS-269: an edit made and undone between the run's start and end is not
/// stamped. Proofs (2026-12-08, with Edit): run_test's first
/// `check_tested_tree` removed -> red (the clippy/nextest row); its second
/// removed -> red (the nextest/no-run row); restored -> green.
#[cfg(unix)]
#[test]
fn ci_steps_all_runs_and_judges_the_gate_env_check() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (repo, bin, grammar) = (
        dir.path().join("repo"),
        dir.path().join("bin"),
        dir.path().join("grammar"),
    );
    let exe = |p: std::path::PathBuf, body: &str| {
        std::fs::write(&p, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/ci-steps"),
        repo.join("scripts/ci-steps"),
    )
    .unwrap();
    // TLS-135: ci-steps sources it (with no slot here it checks nothing).
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry"),
        repo.join("scripts/build-entry"),
    )
    .unwrap();
    // ⟨TLS-308⟩ build-entry's heal_target runs it on the scratch target folder.
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/target_heal.py"),
        repo.join("scripts/target_heal.py"),
    )
    .unwrap();
    // TLS-149: `perf-bounds` sources awake-clock. Its host-suspended is a stub
    // below: the real one runs python3, which this test stubs and counts.
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/awake-clock"),
        repo.join("scripts/awake-clock"),
    )
    .unwrap();
    // ENG-110: `build` runs check-ir-image on the binary; the stub build makes none.
    for s in [
        // TLS-149: prints no clock, so awake-clock counts wall time (said in the line).
        "host-suspended",
        "require-rttime",
        "nextest-priority-check",
        "check-ir-image",
        // TLS-117: `locale` runs it (gcc over the real grammar).
        "check-parse-path-locale",
    ] {
        exe(repo.join("scripts").join(s), "echo stub");
    }
    // The stamp's path is `stub` (in the repo), and so is the tree, or `edited`
    // while the EDIT_MARK file exists (TLS-269: an edit made and undone).
    exe(
        repo.join("scripts/tree-stamp"),
        r#"[ "${1:-}" = --path ] && { echo stub; exit 0; }; [ -n "${EDIT_MARK:-}" ] && [ -e "$EDIT_MARK" ] && { echo edited; exit 0; }; echo stub"#,
    );
    // TLS-230: gate-inert scans the real crate's Rust sources, which this repo
    // lacks; the stub exits GI_RC.
    exe(repo.join("scripts/gate-inert"), r#"exit "${GI_RC:-0}""#);
    // The gate-env step: logs its call and exits GE_RC.
    exe(
        repo.join("scripts/gate-env"),
        r#"echo "gate-env $*" >> "$GE_LOG"; exit "${GE_RC:-0}""#,
    );
    // TLS-190: the suspend windows. `--window-start` hands out tokens 1, 2, ...
    // in call order (fmt 1, clippy 2, clippy-windows 3, gen-syntax 4, locale 5,
    // gate-env 6, gate-inert 7, test 8 (the tests' build in it, TLS-322), the
    // background build 9, perf-bounds' own 10); `--window-check` says
    // VOID for the tokens VOID_WINDOWS lists, clear for the rest. Every other
    // mode prints `stub` as before.
    exe(
        repo.join("scripts/host-suspended"),
        r#"case "$1" in
--window-start) n=$(( $(cat "$WIN_COUNT" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$WIN_COUNT"; echo "$n 0" ;;
--window-check) set -- $2; case " ${VOID_WINDOWS:-} " in *" $1 "*) echo "VOID: host suspended 5 s (log: stub)"; exit 66 ;; esac ;;
*) echo stub ;;
esac"#,
    );
    // TLS-108: `perf-bounds` asks `cargo test --no-run` for its test binary (the
    // JSON artifact line); the stub names `/bin/true`.
    // TLS-113: the stand-in lists the one timing test the temp repo's
    // tests/perf_bounds.rs declares, as `perf-bounds` now checks before it runs.
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    std::fs::write(
        repo.join("tests/perf_bounds.rs"),
        "mod release_checks {\n    #[test]\n    fn t() {}\n}\n",
    )
    .unwrap();
    let perf = bin.join("perf-bounds-stand-in");
    exe(
        perf.clone(),
        r#"[ "$1" = --list ] && [ "$4" != --ignored ] && echo "release_checks::t: test"; exit 0"#,
    );
    exe(
        bin.join("cargo"),
        &format!(
            // ⟨TLS-269⟩ With EDIT_MARK set the tree is edited at `cargo clippy`
            // (EDIT_AT=clippy: before the test step) or `cargo nextest run`
            // (EDIT_AT=nextest: during it), and undone at `cargo nextest run`
            // (UNDO_AT=nextest) or perf-bounds' `--no-run` (UNDO_AT=no-run).
            r#"if [ -n "${{EDIT_MARK:-}}" ]; then case "$UNDO_AT|$*" in "nextest|nextest run "* | "no-run|"*" --no-run"*) rm -f "$EDIT_MARK" ;; esac; case "$EDIT_AT|$*" in "clippy|clippy "* | "nextest|nextest run "*) touch "$EDIT_MARK" ;; esac; fi; echo "$*" >> "$CARGO_ARGS_LOG"; case " $* " in " nextest run "*" --no-run ") exit "${{PREBUILD_RC:-0}}" ;; *" --no-run "*) echo '{{"profile":{{"test":true}},"target":{{"name":"perf_bounds"}},"executable":"{}"}}' ;; " build "*) exit "${{BUILD_RC:-0}}" ;; esac; exit 0"#,
            perf.display()
        ),
    );
    // TLS-240: `clippy-windows` checks the Windows target and MinGW's gcc before
    // its (stub) cargo runs; stand-ins, so the test needs neither on the host.
    exe(
        bin.join("rustup"),
        r#"[ "$*" = "target list --installed" ] && [ -z "${NO_WIN_TARGET:-}" ] && echo x86_64-pc-windows-gnu; exit 0"#,
    );
    exe(bin.join("x86_64-w64-mingw32-gcc"), "exit 0");
    crate::git::run(&repo, &["init", "-q"]);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let log = dir.path().join("gate-env.log");
    let count = dir.path().join("windows");
    let cargo_args = dir.path().join("cargo-args");
    let run_with = |rc: &str, extra: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&log);
        let _ = std::fs::remove_file(&count);
        let _ = std::fs::remove_file(&cargo_args);
        // The gate stamp: the tree-stamp stub's `--path` prints `stub`, and so
        // does its tree; SEED_STAMP leaves a pass stamp for that tree first.
        let _ = std::fs::remove_file(repo.join("stub"));
        let _ = std::fs::remove_file(repo.join(".git/gate-local/stub"));
        if extra.iter().any(|(k, _)| *k == "SEED_STAMP") {
            std::fs::write(repo.join("stub"), "stub\n").unwrap();
        }
        let mut cmd = crate::clean_env::command("bash");
        // ⟨TLS-261⟩ One pipe, so the last line is the real last line.
        crate::cdo_slot::owned(&mut cmd)
            .args(["-c", r#"exec bash "$0" all 2>&1"#])
            .arg(repo.join("scripts/ci-steps"))
            .current_dir(&repo)
            .env("PATH", &path)
            .env("HOME", dir.path())
            .env("TREE_SITTER_AL_PATH", &grammar)
            .env("CARGO_TARGET_DIR", dir.path().join("target"))
            // ⟨TLS-316⟩ perf-bounds sweeps and fills it: never the host's.
            .env("TMPDIR", dir.path())
            .env("GE_LOG", &log)
            .env("GE_RC", rc)
            .env("WIN_COUNT", &count)
            .env("CARGO_ARGS_LOG", &cargo_args)
            // TLS-108: the temp repo has no cdo-slot; a slot folder that cannot
            // be made takes perf-bounds' no-slot path (said in its line).
            .env("CDO_SLOT_DIR", "/proc/no-slot-here");
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let out = crate::on_host(&mut cmd, "x86_64")
            .output()
            .expect("spawn bash scripts/ci-steps all");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out.status.code(), text)
    };
    let last = |text: &str| text.lines().last().unwrap_or_default().to_string();
    let run = |rc: &str| run_with(rc, &[]);
    let (code, text) = run("0");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap_or_default(),
        "gate-env \n"
    );
    // ⟨TLS-240⟩ Both shipped passes reach cargo for the Windows target.
    let args = std::fs::read_to_string(&cargo_args).unwrap_or_default();
    for pass in [
        "clippy -p al-sem -p al-syntax --release --target x86_64-pc-windows-gnu --lib --bins",
        "clippy -p al-sem --release --target x86_64-pc-windows-gnu --no-default-features",
    ] {
        assert!(args.lines().any(|l| l.starts_with(pass)), "{pass}: {args}");
    }
    assert!(text.contains("=== ci-steps: gate-inert ==="), "{text}");
    // ⟨TLS-261⟩ The run's verdict, and the stamp only on a whole pass. ⟨TLS-299⟩ A
    // local pass writes no stamp: its claimed diagnostic (gate-local/<tree>) instead.
    let local_rec = repo.join(".git/gate-local/stub");
    assert_eq!(last(&text), "ci-steps: PASS (10 steps)", "{text}");
    assert!(!repo.join("stub").exists(), "a local pass stamped: {text}");
    assert!(local_rec.exists(), "{text}");
    // A failed run: its verdict last, no stamp, and its tree's old one gone.
    let (code, text) = run_with("1", &[("SEED_STAMP", "1")]);
    assert_eq!(
        code,
        Some(1),
        "a red gate-env check must fail `all`: {text}"
    );
    assert!(text.contains("FAILED at 'gate-env'"), "{text}");
    assert_eq!(
        last(&text),
        "ci-steps: FAILED (1 of 10 steps: gate-env)",
        "{text}"
    );
    assert!(!repo.join("stub").exists(), "{text}");
    // A red gate-inert fails `all` too.
    let (code, text) = run_with("0", &[("GI_RC", "1")]);
    assert_eq!(code, Some(1), "a red gate-inert must fail `all`: {text}");
    assert!(text.contains("FAILED at 'gate-inert'"), "{text}");
    // ⟨TLS-240⟩ `all` lints for Windows too, and a host without the target
    // fails that step by name rather than skipping it.
    assert!(text.contains("=== ci-steps: clippy-windows ==="), "{text}");
    let (code, text) = run_with("0", &[("NO_WIN_TARGET", "1")]);
    assert_eq!(code, Some(1), "no Windows target must fail `all`: {text}");
    assert!(text.contains("FAILED at 'clippy-windows'"), "{text}");
    assert!(
        text.contains("the x86_64-pc-windows-gnu target is required"),
        "{text}"
    );

    // ⟨TLS-190⟩ Each step's own window (the stub's tokens, above). perf-bounds
    // VOID with every other step green: `all` exits 66, its last line the
    // anchored `ci-steps: VOID at 'perf-bounds'`. The same VOID beside a real
    // failure (gate-env red, its window clear): exit 1, the failure not hidden.
    // A failed step whose own window a suspend overlapped (gate-env, window 6;
    // the background build, window 9) is VOID, not FAILED: exit 66. The same
    // build failure with its window clear: FAILED, 1.
    // Planned proofs: `all_step` treating every non-zero as FAILED -> the
    // gate-env and build VOID cases exit 1 (red); the VOID exit taken even
    // when `rc` is 1 -> the mixed case exits 66 (red); the build's window token
    // taken after its join -> (the stub hands out tokens in order) the build
    // case's token is no longer 9 and it exits 1 (red).
    // ⟨TLS-261 r2⟩ One pipe: the VOID or FAILED verdict is the last line and
    // the only verdict line (the nested perf-bounds step says none of its own).
    let only = |text: &str, line: &str| {
        assert_eq!(verdict_lines(text), [line], "{text}");
        assert_eq!(last(text), line, "{text}");
    };
    let (code, text) = run_with("0", &[("VOID_WINDOWS", "10")]);
    assert_eq!(code, Some(66), "{text}");
    only(&text, "ci-steps: VOID at 'perf-bounds'");
    let (code, text) = run_with("1", &[("VOID_WINDOWS", "10")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAILED at 'gate-env'"), "{text}");
    only(&text, "ci-steps: FAILED (1 of 10 steps: gate-env)");
    let (code, text) = run_with("1", &[("VOID_WINDOWS", "6")]);
    assert_eq!(code, Some(66), "{text}");
    assert!(!text.contains("FAILED at"), "{text}");
    only(&text, "ci-steps: VOID at 'gate-env'");
    // ⟨TLS-322⟩ The tests' build is in the test step's window.
    let (code, text) = run_with("0", &[("VOID_WINDOWS", "8"), ("PREBUILD_RC", "1")]);
    assert_eq!(code, Some(66), "{text}");
    only(&text, "ci-steps: VOID at 'test'");
    let (code, text) = run_with("0", &[("VOID_WINDOWS", "9"), ("BUILD_RC", "1")]);
    assert_eq!(code, Some(66), "{text}");
    only(&text, "ci-steps: VOID at 'build'");
    let (code, text) = run_with("0", &[("BUILD_RC", "1")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAILED at 'build'"), "{text}");
    only(&text, "ci-steps: FAILED (1 of 10 steps: build)");
    // ⟨TLS-269, hole 1⟩ An edit made and undone between the run's start and end,
    // so both read the same tree, while the tests ran on another one: made at
    // clippy and undone during the tests (the test step's first reading sees
    // it), or made during the tests and undone at perf-bounds (its second
    // reading sees it). PASS, and no stamp.
    let mark = dir.path().join("edit-mark");
    for (at, undo) in [("clippy", "nextest"), ("nextest", "no-run")] {
        let (code, text) = run_with(
            "0",
            &[
                ("EDIT_MARK", mark.to_str().unwrap()),
                ("EDIT_AT", at),
                ("UNDO_AT", undo),
            ],
        );
        assert_eq!(code, Some(0), "{at}: {text}");
        assert_eq!(last(&text), "ci-steps: PASS (10 steps)", "{at}: {text}");
        assert!(!mark.exists(), "{at}: the edit was not undone: {text}");
        assert!(
            !local_rec.exists(),
            "{at}: a tree the tests did not see was recorded: {text}"
        );
    }
    // The same run with no edit still writes it.
    let (code, text) = run_with("0", &[("EDIT_MARK", mark.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{text}");
    assert!(local_rec.exists(), "{text}");
}

/// ⟨TLS-261⟩ The lines of a `ci-steps` output that are a run's verdict: PASS,
/// FAILED (with its parenthesis; a step's `FAILED at` line is not one) or VOID.
fn verdict_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| {
            l.starts_with("ci-steps: PASS (")
                || l.starts_with("ci-steps: FAILED (")
                || l.starts_with("ci-steps: VOID at ")
        })
        .collect()
}

/// TLS-141, TLS-230: `ci-steps task` and `task-affected` run the real
/// `scripts/gate-env` (on a scratch copy of `scripts/`), so a script that reads
/// a new variable neither listed as a gate setting nor kept fails the task gate,
/// not only the landing's `ci-steps all` (TLS-127's two cdo-slot variables
/// did). They run `gate-inert` too (stubbed here: it scans the crate's Rust
/// sources, which the scratch repo lacks; a red stub fails both steps). `cargo` and the other helper scripts
/// are stubbed; the copy as it is passes both steps, and with one added script
/// reading `TLS141_UNLISTED_KNOB` both steps fail at `gate-env`, naming it.
/// Plain python3 since TLS-230 (no pytest), so it runs on GitHub CI too.
///
/// Mutations (2026-11-26, r1 form re-checked 2026-11-27, the second again on
/// the r2 form; both again 2026-12-04 on the TLS-230 form; each made with Edit):
/// - `gate-env` taken out of `task`'s step loop -> FAILED (the clean `task` run
///   printed no `=== ci-steps: gate-env ===`); restored -> passed.
/// - `gate-env` taken out of `task-affected`'s step loop -> FAILED (the same
///   check, on the clean `task-affected` run); restored -> passed.
#[cfg(unix)]
#[test]
fn ci_steps_task_runs_the_gate_env_check() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (repo, bin, grammar) = (
        dir.path().join("repo"),
        dir.path().join("bin"),
        dir.path().join("grammar"),
    );
    let exe = |p: std::path::PathBuf, body: &str| {
        std::fs::write(&p, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    crate::copy_dir(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")),
        &repo.join("scripts"),
    );
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    // Not nextest-priority-check: a stub would drop it from gate-env's
    // COMPUTED_READS scan; the real one finds no report, and `test` ignores that.
    for s in [
        "tree-stamp",
        "require-rttime",
        "check-parse-path-locale",
        "gate-inert",
    ] {
        exe(repo.join("scripts").join(s), "echo stub");
    }
    exe(bin.join("cargo"), "exit 0");
    crate::git::run(&repo, &["init", "-q"]);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |step: &str| {
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(repo.join("scripts/ci-steps"))
            .arg(step)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("TREE_SITTER_AL_PATH", &grammar)
            .env("CARGO_TARGET_DIR", dir.path().join("target"));
        let out = cmd.output().expect("spawn bash scripts/ci-steps");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    for step in ["task", "task-affected"] {
        let (code, text) = run(step);
        assert_eq!(code, Some(0), "{step}: the copy as it is passes: {text}");
        for s in ["gate-env", "gate-inert"] {
            assert!(
                text.contains(&format!("=== ci-steps: {s} ===")),
                "{step}: {text}"
            );
        }
    }
    // A red gate-inert fails both steps (TLS-230); then the stub is green again.
    exe(repo.join("scripts/gate-inert"), "exit 1");
    for step in ["task", "task-affected"] {
        let (code, text) = run(step);
        assert_eq!(code, Some(1), "{step}: {text}");
        assert!(text.contains("FAILED at 'gate-inert'"), "{step}: {text}");
    }
    exe(repo.join("scripts/gate-inert"), "echo stub");
    exe(
        repo.join("scripts/tls141-probe"),
        r#"echo "${TLS141_UNLISTED_KNOB:-off}""#,
    );
    for step in ["task", "task-affected"] {
        let (code, text) = run(step);
        assert_eq!(code, Some(1), "{step}: {text}");
        assert!(text.contains("FAILED at 'gate-env'"), "{step}: {text}");
        assert!(text.contains("TLS141_UNLISTED_KNOB"), "{step}: {text}");
    }
}

/// ⟨TLS-261⟩ Every `ci-steps` run ends with its verdict, after every step's
/// own output: a failed step (clippy-dev, ENG-490's) before a passing `test`
/// step makes the LAST line `ci-steps: FAILED (1 of 7 steps: clippy-dev)` and
/// the exit 1; an all-green run ends `ci-steps: PASS (7 steps)`. The gate stamp
/// (`tree-stamp --path`) is written by a green `task` and by `test` alone, never
/// by a `task` whose earlier step failed while its test step passed. stdout and
/// stderr go to one pipe, so "last" is the real order. `cargo` and the helper
/// scripts are stubbed (`cargo clippy` exits CLIPPY_RC).
///
/// Proofs (2026-12-08, with Edit; /work/.al-sem/tools-notes/tls261/proofs.md):
/// - `verdict` call taken out of task's branch -> red (last line is the test
///   step's output); restored -> green.
/// - `failed+=("$s")` taken out of task's loop -> red (last line `PASS (7
///   steps)` after a failed step); restored -> green.
/// - task's steps started without `--in-run` -> red (the stamp is written
///   after the clippy-dev failure); restored -> green.
/// - `all`'s `test` step started without `--in-run` ->
///   `ci_steps_all_runs_and_judges_the_gate_env_check` red (the stamp is
///   written after the gate-env failure); restored -> green.
///
/// Review r1: a tree that moved during the run (the stub's MOVING) passes and
/// is not stamped; a failed run removes an older stamp for its own tree; a run
/// stopped after its green test step (the fresh admission refused by a
/// `cdo-slot` stub) ends `ci-steps: FAILED (stopped during 'test', exit 1)`.
/// Proofs (2026-12-08, with Edit): `write_gate_stamp`'s before/after check
/// removed -> red ("a moved tree was stamped"); the `trap exit_verdict EXIT`
/// install removed -> red (last line build-entry's "stopping"); task's
/// `drop_gate_stamp` removed -> red ("kept its tree's old stamp"); `all`'s
/// `failed+=` and its `verdict` call each removed -> the `all` test red (last
/// line PASS after a failure; the trap's "stopped" line instead of PASS);
/// each restored -> green.
///
/// Review r2: the stamp drop moved after the admission -> red ("a refused run
/// kept the stamp"); `finish` writing the stamp when the verdict echo failed ->
/// red (the /dev/full case); the signal wording removed -> red (`exit 0`); in
/// the `all` test, `said_verdict=1` removed from the VOID exit and the nested
/// perf-bounds VOID line printed again -> red (two verdict lines); each
/// restored -> green. /work/.al-sem/tools-notes/tls261/proofs.md.
///
/// TLS-269 (proofs in /work/.al-sem/tools-notes/tls269/proofs.md, with Edit):
/// two runs in one checkout, in both orders; a stamp in a read-only folder; a
/// passing or refused task-affected keeps the stamp; an end with status 0 and
/// no verdict exits 1. end_drop's stamp drop, its claim drop, the claim check
/// in write_gate_stamp, task-affected's failed-step condition, the emptying
/// fallback and the trap's `exit 1` each removed -> red; restored -> green.
/// Review r1: write_gate_stamp's second claim read removed -> red (row c);
/// end_drop's two drops swapped -> red (row d); the run id dropped from both
/// claim checks -> red (row e; from the first alone, green: the second catches it).
/// (The test step's tree readings: `ci_steps_all_runs_and_judges_the_gate_env_check`.)
#[cfg(unix)]
#[test]
fn ci_steps_ends_with_the_runs_verdict_and_stamps_only_a_pass() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (repo, bin, grammar) = (
        dir.path().join("repo"),
        dir.path().join("bin"),
        dir.path().join("grammar"),
    );
    let exe = |p: std::path::PathBuf, body: &str| {
        std::fs::write(&p, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), "[]").unwrap();
    for s in ["ci-steps", "build-entry", "target_heal.py"] {
        std::fs::copy(
            format!("{}/scripts/{s}", env!("CARGO_MANIFEST_DIR")),
            repo.join("scripts").join(s),
        )
        .unwrap();
    }
    for s in [
        "require-rttime",
        "nextest-priority-check",
        "check-parse-path-locale",
        "gate-env",
        "gate-inert",
    ] {
        // `exit 0`: green even when stdout cannot be written (the /dev/full case).
        exe(repo.join("scripts").join(s), "echo stub; exit 0");
    }
    let stamp = dir.path().join("gate-stamp");
    // `tree-1`, or with MOVING set a new tree on every read (an edit during the run).
    // The stamp's path: STAMP_PATH when set (TLS-269: a read-only folder).
    // ⟨TLS-269 r1⟩ With HOLD set, once `<HOLD>.armed` exists (made by the cargo
    // stub, below) the HOLD_AT-th `--path` call makes `<HOLD>.hit` and waits for
    // `<HOLD>.go`: a fixed point inside write_gate_stamp or end_drop.
    exe(
        repo.join("scripts/tree-stamp"),
        &format!(
            r#"if [ "${{1:-}}" = --path ]; then if [ -n "${{HOLD:-}}" ] && [ -e "$HOLD.armed" ]; then n=$(( $(cat "$HOLD.n" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$HOLD.n"; if [ "$n" = "$HOLD_AT" ]; then touch "$HOLD.hit"; for _ in $(seq 600); do [ -e "$HOLD.go" ] && break; sleep 0.1; done; fi; fi; echo "${{STAMP_PATH:-{}}}"; elif [ -n "${{MOVING:-}}" ]; then n=$(( $(cat "$MOVING" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$MOVING"; echo "tree-$n"; else echo tree-1; fi"#,
            stamp.display()
        ),
    );
    // The test step's own green summary is the last thing it prints. With
    // STOP_MARK set, the test step makes the mark, and the cdo-slot stub then
    // refuses the run's fresh admission after it (build-entry: "stopping").
    // HOLD_ARM_ON: `nextest` arms HOLD at `cargo nextest run`, `doc` at the doc-tests.
    exe(
        bin.join("cargo"),
        r#"[ -z "${HOLD:-}" ] || case "${HOLD_ARM_ON:-}|$*" in "nextest|nextest run "* | "doc|test "*"--doc"*) touch "$HOLD.armed" ;; esac; [ "$1" = clippy ] && exit "${CLIPPY_RC:-0}"; if [ "$1" = nextest ] && [ "$2" = run ]; then [ -z "${STOP_MARK:-}" ] || touch "$STOP_MARK"; if [ -n "${SLEEP_MARK:-}" ]; then touch "$SLEEP_MARK"; [ -z "${WAIT_FOR:-}" ] || for _ in $(seq 600); do [ -e "$WAIT_FOR" ] && break; sleep 0.1; done; sleep "${SLEEP_S:-3}"; fi; echo "Summary: 9 tests run: 9 passed"; exit "${NEXTEST_RC:-0}"; fi; exit 0"#,
    );
    exe(
        repo.join("scripts/cdo-slot"),
        r#"[ "$1" = probe ] && echo "held=0 own=0 timed=0 small=0"; [ "$1" = enter ] && [ -n "${STOP_MARK:-}" ] && [ -e "$STOP_MARK" ] && exit 6; exit 0"#,
    );
    // ⟨TLS-299⟩ With HOLD_AT=date, the hold is at write_claimed's `date -Iseconds`:
    // after its first claim read, before its write.
    let real_date = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("date"))
        .find(|p| p.is_file())
        .unwrap();
    exe(
        bin.join("date"),
        &format!(
            r#"if [ -n "${{HOLD:-}}" ] && [ "${{HOLD_AT:-}}" = date ] && [ "$*" = -Iseconds ] && [ -e "$HOLD.armed" ]; then touch "$HOLD.hit"; for _ in $(seq 600); do [ -e "$HOLD.go" ] && break; sleep 0.1; done; fi; exec {real_date:?} "$@""#
        ),
    );
    crate::git::run(&repo, &["init", "-q"]);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    // `ci-steps <step>` with its environment, stdout and stderr on one pipe.
    // ⟨TLS-308⟩ Each run builds in a target folder of its own: runs on one target
    // take turns at its heal lock (each holds it shared to its end), and the runs
    // below overlap on purpose. The stamp and claim are per checkout, not per target.
    let runs = std::cell::Cell::new(0u32);
    let command = |step: &str, extra: &[(&str, std::path::PathBuf)]| {
        runs.set(runs.get() + 1);
        let mut cmd = crate::clean_env::command("bash");
        cmd.args(["-c", r#"exec bash "$0" "$1" 2>&1"#])
            .arg(repo.join("scripts/ci-steps"))
            .arg(step)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("TREE_SITTER_AL_PATH", &grammar)
            .env(
                "CARGO_TARGET_DIR",
                dir.path().join(format!("target-{}", runs.get())),
            )
            .env("CDO_SLOT_DIR", "/proc/no-slot-here");
        for (k, v) in extra {
            cmd.env(k, v);
        }
        cmd
    };
    // ⟨TLS-299⟩ A local pass writes no stamp: its claimed diagnostic
    // `gate-local/tree-1`, through the same claim checks. "Stamped" below is either:
    // the seeded (old-form) stamp kept, or that diagnostic written.
    let local = repo.join(".git/gate-local/tree-1");
    let evidence = || stamp.exists() || local.exists();
    let clear = || {
        let _ = std::fs::remove_file(&stamp);
        let _ = std::fs::remove_file(&local);
    };
    // <step>, its environment, and whether a stamp for `tree-1` is there before.
    let run_env = |step: &str, extra: &[(&str, std::path::PathBuf)], seeded: bool| {
        clear();
        if seeded {
            std::fs::write(&stamp, "tree-1\n").unwrap();
        }
        let out = command(step, extra)
            .output()
            .expect("spawn bash scripts/ci-steps");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let last = text.lines().last().unwrap_or_default().to_string();
        (out.status.code(), last, evidence(), text)
    };
    let run =
        |step: &str, clippy_rc: &str| run_env(step, &[("CLIPPY_RC", clippy_rc.into())], false);
    // clippy-dev fails before the green test step: the verdict names it, last.
    let (code, last, stamped, text) = run("task", "1");
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        last, "ci-steps: FAILED (1 of 7 steps: clippy-dev)",
        "{text}"
    );
    assert!(text.contains("Summary: 9 tests run: 9 passed"), "{text}");
    assert!(!stamped, "a failed task run wrote the gate stamp: {text}");
    // All green: PASS last, and the stamp names the tree.
    let (code, last, stamped, text) = run("task", "0");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(last, "ci-steps: PASS (7 steps)", "{text}");
    assert!(stamped && !stamp.exists(), "{text}");
    let rec = std::fs::read_to_string(&local).unwrap();
    assert!(
        rec.starts_with("task ") && rec.contains(" local run=") && rec.ends_with('\n'),
        "{rec:?}"
    );
    // task-affected: the same verdict; it runs no `test` step, so no stamp.
    let (code, last, stamped, text) = run("task-affected", "1");
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        last, "ci-steps: FAILED (1 of 7 steps: clippy-dev-all)",
        "{text}"
    );
    assert!(!stamped, "{text}");
    let (code, last, _, text) = run("task-affected", "0");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(last, "ci-steps: PASS (7 steps)", "{text}");
    // A single step: its own verdict; `test` alone still writes the stamp.
    let (code, last, stamped, text) = run("test", "0");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(last, "ci-steps: PASS (1 step)", "{text}");
    assert!(stamped, "{text}");
    let (code, last, _, text) = run("clippy-dev", "1");
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(last, "ci-steps: FAILED (1 of 1 step: clippy-dev)", "{text}");
    // ⟨r1 P2-1⟩ The tree moved during the run: PASS, but no stamp (task, test alone).
    for step in ["task", "test"] {
        let moving = dir.path().join(format!("moving-{step}"));
        let (code, last, stamped, text) = run_env(step, &[("MOVING", moving)], false);
        assert_eq!(code, Some(0), "{step}: {text}");
        assert!(last.starts_with("ci-steps: PASS ("), "{step}: {text}");
        assert!(!stamped, "{step}: a moved tree was stamped: {text}");
    }
    // ⟨r1 P3-3⟩ A pass stamp for this very tree goes when a run of it fails.
    let (code, _, stamped, text) = run_env("task", &[("CLIPPY_RC", "1".into())], true);
    assert_eq!(code, Some(1), "{text}");
    assert!(!stamped, "a failed run kept its tree's old stamp: {text}");
    // ⟨r1 P3-1⟩ Stopped after a green test step (the fresh admission refused):
    // the last line still says FAILED and where.
    let slot = dir.path().join("slot");
    let mark = dir.path().join("stop-mark");
    let (code, last, stamped, text) = run_env(
        "task",
        &[("CDO_SLOT_DIR", slot), ("STOP_MARK", mark.clone())],
        false,
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("Summary: 9 tests run: 9 passed"), "{text}");
    assert!(text.contains("stopping"), "{text}");
    assert_eq!(
        last, "ci-steps: FAILED (stopped during 'test', exit 1)",
        "{text}"
    );
    assert!(!stamped, "{text}");
    // ⟨r2, sol P2a⟩ The stamp goes before anything can refuse the run: refused
    // at its start (the admission), each judging run leaves no stamp for its tree.
    // ⟨TLS-269, item 7⟩ task-affected aside: refused, it judged nothing (below).
    std::fs::write(&mark, "").unwrap();
    for step in ["task", "task-affected", "test"] {
        let (code, last, stamped, text) = run_env(
            step,
            &[
                ("CDO_SLOT_DIR", dir.path().join("slot")),
                ("STOP_MARK", mark.clone()),
            ],
            true,
        );
        assert_eq!(code, Some(1), "{step}: {text}");
        assert_eq!(
            last, "ci-steps: FAILED (stopped before its first step, exit 1)",
            "{step}: {text}"
        );
        if step == "task-affected" {
            assert!(stamped, "a refused task-affected dropped the stamp: {text}");
        } else {
            assert!(!stamped, "{step}: a refused run kept the stamp: {text}");
        }
    }
    // ⟨TLS-269, item 7⟩ A passing task-affected keeps a valid stamp for its tree.
    let (code, _, stamped, text) = run_env("task-affected", &[], true);
    assert_eq!(code, Some(0), "{text}");
    assert!(stamped, "a passing task-affected dropped the stamp: {text}");
    // ⟨r2, Fable N1/N4⟩ A failed `test` alone and a failed `task-affected` drop it too.
    let (code, _, stamped, text) = run_env("test", &[("NEXTEST_RC", "1".into())], true);
    assert_eq!(code, Some(1), "{text}");
    assert!(!stamped, "a failed lone test kept the stamp: {text}");
    let (code, _, stamped, text) = run_env("task-affected", &[("CLIPPY_RC", "1".into())], true);
    assert_eq!(code, Some(1), "{text}");
    assert!(!stamped, "a failed task-affected kept the stamp: {text}");
    // ⟨TLS-269, hole 2⟩ Two runs in one checkout, both on tree-1. Each holds in
    // its `cargo nextest run` (SLEEP_MARK made, then WAIT_FOR awaited), so the
    // order is fixed. (a) B (task, its tests red) starts, A (test alone) passes
    // and stamps, then B fails: B's failure drops A's stamp.
    let wait_for = |m: &std::path::Path| {
        let start = std::time::Instant::now();
        while !m.exists() {
            assert!(start.elapsed().as_secs() < 60, "{} never made", m.display());
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let mk = |n: &str| dir.path().join(format!("tls269-{n}"));
    clear();
    let b = command(
        "task",
        &[
            ("SLEEP_MARK", mk("b-in")),
            ("WAIT_FOR", mk("b-go")),
            ("SLEEP_S", "0".into()),
            ("NEXTEST_RC", "1".into()),
        ],
    )
    .stdout(std::process::Stdio::piped())
    .spawn()
    .expect("spawn run B");
    wait_for(&mk("b-in"));
    let (code, last, stamped, text) = run_env("test", &[], false);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(last, "ci-steps: PASS (1 step)", "{text}");
    assert!(stamped, "A's pass wrote no stamp: {text}");
    std::fs::write(mk("b-go"), "").unwrap();
    let out = b.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        !evidence(),
        "a run that failed on tree-1 left the other run's stamp: {text}"
    );
    // (b) B (task, red) starts; A (test alone) starts and holds; B fails while A
    // runs; A then passes: no stamp (B's failure took A's claim on tree-1).
    let b = command(
        "task",
        &[
            ("SLEEP_MARK", mk("b2-in")),
            ("WAIT_FOR", mk("a2-in")),
            ("SLEEP_S", "0".into()),
            ("NEXTEST_RC", "1".into()),
        ],
    )
    .stdout(std::process::Stdio::piped())
    .spawn()
    .expect("spawn run B");
    wait_for(&mk("b2-in"));
    let a = command(
        "test",
        &[
            ("SLEEP_MARK", mk("a2-in")),
            ("WAIT_FOR", mk("a2-go")),
            ("SLEEP_S", "0".into()),
        ],
    )
    .stdout(std::process::Stdio::piped())
    .spawn()
    .expect("spawn run A");
    let out = b.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    std::fs::write(mk("a2-go"), "").unwrap();
    let out = a.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(
        text.lines().last(),
        Some("ci-steps: PASS (1 step)"),
        "{text}"
    );
    assert!(
        !evidence(),
        "a pass stamped the tree another run had failed on meanwhile: {text}"
    );
    // `test` alone with its environment, started in the background.
    let spawn = |extra: &[(&str, std::path::PathBuf)]| {
        command("test", extra)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn ci-steps test")
    };
    let finish = |c: std::process::Child| {
        let out = c.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out.status.code(), text)
    };
    let held = |n: &str| -> Vec<(&str, std::path::PathBuf)> {
        vec![
            ("SLEEP_MARK", mk(&format!("{n}-in"))),
            ("WAIT_FOR", mk(&format!("{n}-go"))),
            ("SLEEP_S", "0".into()),
        ]
    };
    // ⟨TLS-269 r1, B1⟩ (c) B (red) starts and holds in its tests; A starts (its
    // claim is the live one) and stops in write_gate_stamp after its claim check,
    // before its write (its 3rd `--path` call after the doc-tests); B fails and
    // ends; A writes. A's second read of its claim takes the stamp back.
    let mut b_env = held("b4");
    b_env.push(("NEXTEST_RC", "1".into()));
    let b = spawn(&b_env);
    wait_for(&mk("b4-in"));
    // ⟨TLS-299⟩ The point is write_claimed's date read (HOLD_AT=date), as the old
    // stamp writer's `--path` call was.
    let a = spawn(&[
        ("HOLD", mk("a4")),
        ("HOLD_ARM_ON", "doc".into()),
        ("HOLD_AT", "date".into()),
    ]);
    wait_for(&mk("a4.hit"));
    std::fs::write(mk("b4-go"), "").unwrap();
    let (code, text) = finish(b);
    assert_eq!(code, Some(1), "{text}");
    std::fs::write(mk("a4.go"), "").unwrap();
    let (code, text) = finish(a);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        !evidence(),
        "a pass that checked its claim before another run failed on the tree stamped it: {text}"
    );
    // (d) B (red) starts and holds; A starts and holds; B fails and stops in
    // end_drop between its two drops (its 2nd `--path` call after its tests);
    // A then passes whole; B goes on. end_drop drops the claim first, so A finds
    // none and writes no stamp (stamp first: A stamps, and B's claim drop comes
    // too late to stop it).
    let mut b_env = held("b5");
    b_env.extend([
        ("NEXTEST_RC", "1".into()),
        ("HOLD", mk("b5")),
        ("HOLD_ARM_ON", "nextest".into()),
        ("HOLD_AT", "2".into()),
    ]);
    let b = spawn(&b_env);
    wait_for(&mk("b5-in"));
    let a = spawn(&held("a5"));
    wait_for(&mk("a5-in"));
    std::fs::write(mk("b5-go"), "").unwrap();
    wait_for(&mk("b5.hit"));
    std::fs::write(mk("a5-go"), "").unwrap();
    let (code, text) = finish(a);
    assert_eq!(code, Some(0), "{text}");
    std::fs::write(mk("b5.go"), "").unwrap();
    let (code, btext) = finish(b);
    assert_eq!(code, Some(1), "{btext}");
    assert!(
        !evidence(),
        "a pass stamped the tree a run was failing on (stamp dropped before the claim): {text}"
    );
    // ⟨TLS-269 r1, S1⟩ (e) Three runs on tree-1: A holds in its tests; B starts,
    // fails and ends (A's claim, replaced by B's, is gone); C starts and holds
    // (claim `C tree-1`); A passes: the claim names the tree but not A, so no
    // stamp. C then passes and stamps (it started after B's failure).
    let a = spawn(&held("a6"));
    wait_for(&mk("a6-in"));
    let (code, _, _, text) = run_env("test", &[("NEXTEST_RC", "1".into())], false);
    assert_eq!(code, Some(1), "{text}");
    let c = spawn(&held("c6"));
    wait_for(&mk("c6-in"));
    std::fs::write(mk("a6-go"), "").unwrap();
    let (code, text) = finish(a);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        !evidence(),
        "A stamped on C's claim, after B failed on the tree during A's run: {text}"
    );
    std::fs::write(mk("c6-go"), "").unwrap();
    let (code, text) = finish(c);
    assert_eq!(code, Some(0), "{text}");
    assert!(evidence(), "C's whole pass wrote no stamp: {text}");
    // ⟨TLS-269, item 3⟩ A stamp in a folder it cannot be removed from is emptied,
    // so it names no tree, and the run goes on to its own verdict.
    let ro = dir.path().join("tls269-ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::write(ro.join("gate-stamp"), "tree-1\n").unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (code, last, _, text) = run_env(
        "task",
        &[
            ("STAMP_PATH", ro.join("gate-stamp")),
            ("CLIPPY_RC", "1".into()),
        ],
        false,
    );
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        last, "ci-steps: FAILED (1 of 7 steps: clippy-dev)",
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(ro.join("gate-stamp")).unwrap(),
        "",
        "the stamp in a read-only folder still names the tree: {text}"
    );
    // ⟨TLS-269, item 8⟩ A run that ends with status 0 and no verdict of its own
    // (build-entry stubbed to `exit 0`) says so and exits 1.
    std::fs::write(
        repo.join("scripts/build-entry"),
        "build_entry() { exit 0; }\n",
    )
    .unwrap();
    let (code, last, _, text) = run_env("fmt", &[], false);
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry"),
        repo.join("scripts/build-entry"),
    )
    .unwrap();
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        last,
        "ci-steps: FAILED (stopped before its first step: a signal, or an end with no verdict)",
        "{text}"
    );
    // ⟨r2, sol P2d⟩ A PASS whose verdict line cannot be written writes no stamp
    // (the exit is the run's, 0: every step passed).
    let full = crate::clean_env::command("bash")
        .args(["-c", r#"exec bash "$0" test >/dev/full 2>/dev/null"#])
        .arg(repo.join("scripts/ci-steps"))
        .current_dir(&repo)
        .env("PATH", &path)
        .env("TREE_SITTER_AL_PATH", &grammar)
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .env("CDO_SLOT_DIR", "/proc/no-slot-here")
        .status()
        .expect("spawn bash scripts/ci-steps test");
    assert!(full.success(), "{full:?}");
    assert!(!evidence(), "a stamp with no verdict line written");
    // ⟨r2, Fable N3⟩ Ended by a signal during the test step: FAILED, not
    // "exit 0", and a non-zero exit.
    let sleep_mark = dir.path().join("sleep-mark");
    let child = crate::clean_env::command("bash")
        .args(["-c", r#"exec bash "$0" task 2>&1"#])
        .arg(repo.join("scripts/ci-steps"))
        .current_dir(&repo)
        .env("PATH", &path)
        .env("TREE_SITTER_AL_PATH", &grammar)
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .env("CDO_SLOT_DIR", "/proc/no-slot-here")
        .env("SLEEP_MARK", &sleep_mark)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn bash scripts/ci-steps task");
    let start = std::time::Instant::now();
    while !sleep_mark.exists() {
        assert!(
            start.elapsed().as_secs() < 60,
            "the test step never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let killed = crate::clean_env::command("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(!out.status.success(), "{text}");
    // The killed run's last line; the orphaned test step still prints after it.
    assert_eq!(
        verdict_lines(&text),
        ["ci-steps: FAILED (stopped during 'test': a signal, or an end with no verdict)"],
        "{text}"
    );
}

/// TLS-144: `scripts/gate-env` on a scratch copy of `scripts/` with added
/// files. (1) `tls144-lib` and `tls144-lib2` have no shebang, no `.sh` suffix
/// and no shellcheck line; `tls144-probe` sources them as
/// `"$(dirname "$0")/NAME"`, lib2 only second on a line (`source a && source
/// b`), so their reads are scanned. (2) `tls144-dyn` sources what gate-env
/// cannot resolve, a failure each, never a skip: `"$lib"` alone (:3), in
/// `if ! source "$lib"; then` (:4), after a multi-line string closes (:11),
/// in backticks (:12), after `$'it\'s'` (:13) and after a heredoc holding
/// `it's` (:18); `<(echo x)` after `source` (:5) and `.` (:6); `. \` with the
/// path on the next line (:7); `. -- "$lib"` (:9); `source \$lib` (:14);
/// inside a string, in a backtick substitution (:19) and in `$(...)` (:20).
/// `tls144-heredoc-src`: a heredoc holding `it's`, then a source on the line
/// that closes a multi-line string (:6), which both readings would miss if
/// the carried one read the heredoc body.
/// (3) `tls144-order`: a plain read
/// counts unless a top-of-file assignment on an earlier line, or an earlier
/// `local` (or `declare` without -g/-p/-n/-I) at its function's own indent,
/// provably runs first. A read before the assignment, `X="$X"`, a bare
/// `export X`, an assignment in an `if`, a `local` in an `if`, `declare -g`,
/// `declare -p`, `declare -I`, a `local` after `false &&`, a `local` inside a
/// multi-line `printf` string, a top-of-file `declare -p X=1` (assigns
/// nothing) and `X=1 cmd` all count; `declare -r X=1` proves X.
/// `tls144-heredoc-local`: a `local` in a `<<-` heredoc body counts as text.
/// `tls144-unclear`: a heredoc never closed makes the file unclear, so its
/// earlier `local` proves nothing. (4) One
/// file each for what ends the top-of-file part (each would hide the cases
/// after it): `false &&` before `X=1` (`tls144-and`), `fi &&` (`tls144-fiand`),
/// a quoted text holding a column-0 `}` (`tls144-string`), and `if echo " fi
/// "; then` with a column-0 body (`tls144-oneline`). The TLS-144 base
/// (2a60aaae3's gate-env) passed this whole copy (exit 0): it missed every case.
///
/// Proofs (2026-12-05, each made with Edit on scripts/gate-env and reverted;
/// run as the same checks on a scratch copy, no cargo; each reverted -> passed):
/// - sourced files not followed (`if kinds.get(t) != "sh" and t != me:` ->
///   `if False:`) -> red: TLS144_SOURCED_KNOB not named.
/// - an unresolved source skipped (`failures.extend(bad)` -> `extend([])`)
///   -> red: no "cannot resolve".
/// - order ignored (`first.get(n, r) < r` -> `n in first`) -> red:
///   TLS144_READ_FIRST and TLS144_SELF not named.
/// - a `local` in a branch taken (`_indent(lines[b]) == base` -> `>= base`)
///   -> red: TLS144_BRANCH_LOCAL not named.
/// - `X=1 cmd` taken as an assignment (`if not rest or ...` -> `if True or
///   ...`) -> red: TLS144_PREFIX not named.
/// - the preamble walks into a block: three edits (block end `i = j + 1` ->
///   `i += 1`; the `_indent(line)` stop dropped; ASSIGN_LINE `^` -> `^\s*`)
///   -> red: TLS144_IN_IF not named. With only the first two it stayed
///   GREEN: ASSIGN_LINE's column-0 anchor is a second layer of the same guard.
///   (The `if` block stands before the function on purpose: after it, the
///   broken walk stopped at the function's own `if` and hid the break.)
///   Re-run on the review-r1 form: red, the same.
///
/// Review r1 (sol, Fable) guards:
/// - a `source` anywhere on the line (SOURCE -> `^\s*(source|\.)\s+`) ->
///   red: TLS144_SECOND_KNOB not named, no "cannot resolve" at tls144-dyn:4.
/// - a continued line ends the top-of-file part (`or _joined(line)` dropped
///   from its stop) -> red: TLS144_AFTER_AND not named.
/// - the same after a block's closer (`or _joined(lines[j])` dropped) -> red:
///   TLS144_AFTER_FI not named.
/// - a `local` the line before continues (`and not _joined(lines[prev])`
///   dropped) -> red: TLS144_LOCAL_AFTER_AND not named.
/// - `declare -g` / `-p` (`set("gpnI")` -> `set("nI")`) -> red:
///   TLS144_DECLARE_G and TLS144_DECLARE_P not named.
/// - a quote open at a block's column-0 line (`if open_: return sets` ->
///   `if False:`) -> red: TLS144_IN_STRING not named.
/// - an opener ending in then/do/{/( is never one line (that `re.search`
///   dropped) -> red: TLS144_ONE_LINE not named.
///
/// Review r2 (Fable) guards:
/// - `. <(` is a source (`and not rest.startswith("<(")` dropped) -> red: :6.
/// - `. \` at the line's end is a source (`and len(rest) > 1` dropped) -> red: :7.
/// - the skip list only after `.` (`word == "." and` dropped) -> red: :14.
/// - `-- X` is X (its `if` -> `if False:`) -> red: :9.
/// - the reading with quotes carried from earlier lines (its loop ->
///   `for state in ([],):`) -> red: :11 and heredoc-src:6. The line-alone
///   reading dropped (`for state in () if line in body else
///   (states[line],):`) stayed GREEN on the r3 form: the heredoc skip (r3)
///   now also guards :18. With the heredoc skip off as well (`pending +=
///   [...]` -> `pending += []`) -> red: :18 (and :19, :20, heredoc-src:6,
///   TLS144_IN_HEREDOC, TLS144_UNCLEAR).
/// - `$'...'` escapes (`elif s.startswith("$'", i):` -> `elif False:`) -> red: :13.
/// - a source after a backtick (the backtick dropped from SOURCE's
///   look-behind) -> red: :12.
/// - `declare -I` (`set("gpnI")` -> `set("gpn")`) -> red: TLS144_DECLARE_I.
///
/// Review r3 (sol, Fable) guards:
/// - a backtick in a string is code (`elif c == "`":` in the string branch ->
///   `elif False:`) -> red: :19.
/// - `$(` in a string is code (that branch's `s.startswith("$(", i) or` dropped)
///   -> red: :20.
/// - a `local` counts only with nothing but `{` open (`code = b not in body and
///   set(states[b]) <= {"{"}` -> `code = b not in body`) -> red: TLS144_IN_PRINTF.
/// - not in a heredoc body (-> `code = set(states[b]) <= {"{"}`) -> red:
///   TLS144_IN_HEREDOC.
/// - an unclear file counts no `local` (`or not clear` dropped) -> red:
///   TLS144_UNCLEAR.
/// - the top-of-file flag allowlist (`set(...) <= ASSIGN_FLAGS` -> `True`) ->
///   red: TLS144_DECLARE_P_TOP.
/// - heredoc bodies out of the carried reading (`pending += [...]` ->
///   `pending += []`) -> red: heredoc-src:6 (and TLS144_IN_HEREDOC,
///   TLS144_UNCLEAR, which read the same heredoc state).
///
/// The `+`-flag refusal has no proof: every `+` flag still assigns, so it only
/// makes the check stricter.
///
/// Review r4 (sol, Fable) guards:
/// - `<<` in `$((`, `((` or `$[` is a shift (`quoted | _arith(...)` -> `quoted`)
///   -> red: TLS144_AFTER_ARITH named (the file reads unclear). arith:10 is
///   still reported under this break: the raw reading catches it.
/// - an unclear file gets the raw reading (`if not clear:` -> `if False:`) ->
///   red: unclear-src:6.
/// - flags per builtin (`ASSIGN_FLAGS[m.group(1)]` -> `ASSIGN_FLAGS["declare"]`)
///   -> red: TLS144_EXPORT_G (`readonly -p` stays out: `-p` is in no list).
/// - `<<\EOF` ends at `EOF` (`.replace("\\", "")` dropped) -> red:
///   TLS144_AFTER_BS_HEREDOC named.
/// - a `#` in backticks ends at the next backtick (`j = s.find(...) if "`" in
///   stack else -1` -> `j = -1`) stayed GREEN: the line ends with a backtick
///   open, so the file reads unclear and the raw reading catches :21. With the
///   raw reading off as well -> red: :21 (and unclear-src:6).
///
/// Every proof above was re-run on the review-r4 form: each red as stated
/// (r1's source-anywhere break now reds :4, :11, :12, :13, :19, :20, :21,
/// heredoc-src:6, arith:10, unclear-src:6 and bs-heredoc:6; the backtick
/// look-behind break :12 and :19; r0's not-followed break also
/// TLS144_SECOND_KNOB; its unresolved-skip break every unresolved line; the
/// carried-reading break also arith:10 and bs-heredoc:6; the r3 flag-allowlist
/// break also TLS144_EXPORT_G and TLS144_READONLY_P). Two now need one more
/// edit, because the raw reading (r4) is a further layer: r2's line-alone
/// proof also needs `if not clear:` -> `if False:` (with it: red :18, :19, :20,
/// :21, heredoc-src:6, unclear-src:6, TLS144_IN_HEREDOC, TLS144_UNCLEAR; with
/// only the two r3 edits: red TLS144_IN_HEREDOC and TLS144_UNCLEAR, no source
/// line), and r3's heredoc-skip proof reds TLS144_IN_HEREDOC and TLS144_UNCLEAR
/// but no longer heredoc-src:6, which the raw reading now catches.
#[cfg(unix)]
#[test]
fn gate_env_scans_sourced_files_and_reads_before_an_assignment() {
    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join("scripts");
    crate::copy_dir(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")),
        &scripts,
    );
    for (name, body) in [
        (
            "tls144-probe",
            concat!(
                "#!/usr/bin/env bash\n",
                "source \"$(dirname \"$0\")/tls144-lib\"\n",
                "source \"$(dirname \"$0\")/tls144-lib\" && source \"$(dirname \"$0\")/tls144-lib2\"\n",
            ),
        ),
        (
            "tls144-lib",
            "# sourced by tls144-probe, not run\necho \"${TLS144_SOURCED_KNOB:-off}\"\n",
        ),
        (
            "tls144-lib2",
            "# sourced by tls144-probe, second on its line\necho \"${TLS144_SECOND_KNOB:-off}\"\n",
        ),
        (
            "tls144-dyn",
            concat!(
                "#!/usr/bin/env bash\n",
                "lib=/x/y\n",
                ". \"$lib\"\n",
                "if ! source \"$lib\"; then exit 1; fi\n",
                "source <(echo x)\n",
                ". <(echo x)\n",
                ". \\\n",
                "    \"$lib\"\n",
                ". -- \"$lib\"\n",
                "x=\"a\n",
                "b\"; source \"$lib\"\n",
                "y=`. \"$lib\"`\n",
                "echo $'it\\'s'; . \"$lib\"\n",
                "source \\$lib\n",
                "cat <<EOF\n",
                "it's\n",
                "EOF\n",
                "source \"$lib\"\n",
                "x=\"`source \"$lib\"`\"\n",
                "x=\"$(source \"$lib\")\"\n",
                "x=\"`echo #`\"; source \"$lib\"\n",
            ),
        ),
        (
            "tls144-arith",
            concat!(
                "#!/usr/bin/env bash\n",
                "n=$((1 << 2))\n",
                "(( n = n << 1 ))\n",
                "m=$[n << 1]\n",
                "f() {\n",
                "    local TLS144_AFTER_ARITH\n",
                "    echo \"$TLS144_AFTER_ARITH\"\n",
                "}\n",
                "x=\"a\n",
                "b\"; source \"$lib\"\n",
            ),
        ),
        (
            "tls144-unclear-src",
            concat!(
                "#!/usr/bin/env bash\n",
                "cat <<''\n",
                "it's\n",
                "\n",
                "x=\"a\n",
                "b\"; source \"$lib\"\n",
            ),
        ),
        (
            "tls144-bs-heredoc",
            concat!(
                "#!/usr/bin/env bash\n",
                "cat <<\\EOF\n",
                "x\n",
                "EOF\n",
                "y=\"a\n",
                "b\"; source \"$lib\"\n",
                "f() {\n",
                "    local TLS144_AFTER_BS_HEREDOC\n",
                "    echo \"$TLS144_AFTER_BS_HEREDOC\"\n",
                "}\n",
            ),
        ),
        (
            "tls144-heredoc-src",
            concat!(
                "#!/usr/bin/env bash\n",
                "cat <<E\n",
                "it's\n",
                "E\n",
                "x=\"a\n",
                "b\"; source \"$lib\"\n",
            ),
        ),
        (
            "tls144-heredoc-local",
            concat!(
                "#!/usr/bin/env bash\n",
                "g() {\n",
                "    cat <<-E\n",
                "    local TLS144_IN_HEREDOC\n",
                "\tE\n",
                "    echo \"$TLS144_IN_HEREDOC\"\n",
                "}\n",
            ),
        ),
        (
            "tls144-unclear",
            concat!(
                "#!/usr/bin/env bash\n",
                "f() {\n",
                "    local TLS144_UNCLEAR\n",
                "    echo \"$TLS144_UNCLEAR\"\n",
                "}\n",
                "cat <<E\n",
                "x\n",
            ),
        ),
        (
            "tls144-and",
            "#!/usr/bin/env bash\nfalse &&\nTLS144_AFTER_AND=1\necho \"$TLS144_AFTER_AND\"\n",
        ),
        (
            "tls144-fiand",
            concat!(
                "#!/usr/bin/env bash\n",
                "if true; then\n",
                "    :\n",
                "fi &&\n",
                "TLS144_AFTER_FI=1\n",
                "echo \"$TLS144_AFTER_FI\"\n",
            ),
        ),
        (
            "tls144-string",
            concat!(
                "#!/usr/bin/env bash\n",
                "g() {\n",
                "    echo \"\n",
                "}\n",
                "\"; echo \"\n",
                "TLS144_IN_STRING=1\n",
                "\"\n",
                "}\n",
                "echo \"$TLS144_IN_STRING\"\n",
            ),
        ),
        (
            "tls144-oneline",
            concat!(
                "#!/usr/bin/env bash\n",
                "if echo \" fi \"; then\n",
                "TLS144_ONE_LINE=1\n",
                "fi\n",
                "echo \"$TLS144_ONE_LINE\"\n",
            ),
        ),
        (
            "tls144-order",
            concat!(
                "#!/usr/bin/env bash\n",
                "TLS144_SET_FIRST=1\n",
                "echo \"$TLS144_SET_FIRST\"\n",
                "declare -p TLS144_DECLARE_P_TOP=1\n",
                "echo \"$TLS144_DECLARE_P_TOP\"\n",
                "declare -r TLS144_DECLARE_R=1\n",
                "echo \"$TLS144_DECLARE_R\"\n",
                "export -g TLS144_EXPORT_G=1\n",
                "echo \"$TLS144_EXPORT_G\"\n",
                "readonly -p TLS144_READONLY_P=1\n",
                "echo \"$TLS144_READONLY_P\"\n",
                "export TLS144_EXPORTED=1\n",
                "echo \"$TLS144_EXPORTED\"\n",
                "echo \"$TLS144_READ_FIRST\"\n",
                "TLS144_READ_FIRST=1\n",
                "TLS144_SELF=\"$TLS144_SELF\"\n",
                "export TLS144_BARE\n",
                "echo \"$TLS144_BARE\"\n",
                "if true; then\n",
                "    TLS144_IN_IF=1\n",
                "fi\n",
                "echo \"$TLS144_IN_IF\"\n",
                "f() {\n",
                "    local TLS144_LOCAL\n",
                "    echo \"$TLS144_LOCAL\"\n",
                "    if true; then\n",
                "        local TLS144_BRANCH_LOCAL=1\n",
                "    fi\n",
                "    echo \"$TLS144_BRANCH_LOCAL\"\n",
                "    declare TLS144_DECLARED\n",
                "    echo \"$TLS144_DECLARED\"\n",
                "    declare -g TLS144_DECLARE_G\n",
                "    echo \"$TLS144_DECLARE_G\"\n",
                "    declare -p TLS144_DECLARE_P\n",
                "    echo \"$TLS144_DECLARE_P\"\n",
                "    declare -I TLS144_DECLARE_I\n",
                "    echo \"$TLS144_DECLARE_I\"\n",
                "    false &&\n",
                "    local TLS144_LOCAL_AFTER_AND\n",
                "    echo \"$TLS144_LOCAL_AFTER_AND\"\n",
                "    printf '%s\\n' '\n",
                "    local TLS144_IN_PRINTF\n",
                "    '\n",
                "    echo \"$TLS144_IN_PRINTF\"\n",
                "}\n",
                "TLS144_PREFIX=1 true\n",
                "echo \"$TLS144_PREFIX\"\n",
            ),
        ),
    ] {
        std::fs::write(scripts.join(name), body).unwrap();
    }
    let out = crate::clean_env::command("python3")
        .arg(scripts.join("gate-env"))
        .output()
        .expect("spawn python3 scripts/gate-env");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("which gate-env cannot resolve"), "{text}");
    for line in [3, 4, 5, 6, 7, 9, 11, 12, 13, 14, 18, 19, 20, 21] {
        assert!(
            text.contains(&format!("scripts/tls144-dyn:{line} sources ")),
            "{line}: {text}"
        );
    }
    for at in ["heredoc-src:6", "arith:10", "unclear-src:6", "bs-heredoc:6"] {
        assert!(
            text.contains(&format!("scripts/tls144-{at} sources ")),
            "{at}: {text}"
        );
    }
    for read in [
        "TLS144_SOURCED_KNOB",
        "TLS144_SECOND_KNOB",
        "TLS144_READ_FIRST",
        "TLS144_SELF",
        "TLS144_BARE",
        "TLS144_IN_IF",
        "TLS144_BRANCH_LOCAL",
        "TLS144_DECLARE_G",
        "TLS144_DECLARE_P",
        "TLS144_DECLARE_I",
        "TLS144_LOCAL_AFTER_AND",
        "TLS144_PREFIX",
        "TLS144_AFTER_AND",
        "TLS144_AFTER_FI",
        "TLS144_IN_STRING",
        "TLS144_ONE_LINE",
        "TLS144_DECLARE_P_TOP",
        "TLS144_IN_PRINTF",
        "TLS144_IN_HEREDOC",
        "TLS144_UNCLEAR",
        "TLS144_EXPORT_G",
        "TLS144_READONLY_P",
    ] {
        assert!(
            text.contains(&format!("'{read}'")),
            "{read} not named: {text}"
        );
    }
    // Scanned (the file's other reads are named), yet proved assigned first. The last
    // two are locals that count only in a file that reads clear: `$((1 << 2))` and
    // `<<\EOF` must not leave it unclear.
    for assigned_first in [
        "'TLS144_SET_FIRST'",
        "'TLS144_LOCAL'",
        "'TLS144_DECLARED'",
        "'TLS144_DECLARE_R'",
        "'TLS144_EXPORTED'",
        "'TLS144_AFTER_ARITH'",
        "'TLS144_AFTER_BS_HEREDOC'",
    ] {
        assert!(!text.contains(assigned_first), "{assigned_first}: {text}");
    }
}

/// ⟨TLS-308⟩ The boot id `seed_target` runs under (target_heal's test hook).
const SEED_BOOT: &str = "00000000-0000-4000-8000-000000000308";

/// A warm build folder written by hand: one dependency in a profile checked this
/// boot (TLS-308: its `.fingerprint/` and a current marker), plus the two
/// folders `scripts/seed-target` leaves out.
fn warm_target(src: &tempfile::TempDir) {
    std::fs::create_dir_all(src.path().join("debug/deps")).unwrap();
    std::fs::create_dir_all(src.path().join("debug/.fingerprint")).unwrap();
    std::fs::write(src.path().join("debug/deps/a.rlib"), b"x").unwrap();
    std::fs::write(
        src.path().join("debug/.target-heal-boot"),
        format!("{SEED_BOOT}\n"),
    )
    .unwrap();
    std::fs::create_dir_all(src.path().join("flycheck0")).unwrap();
    std::fs::create_dir_all(src.path().join("tmp")).unwrap();
}

fn seed_target(wt: &std::path::Path, src: &std::path::Path) -> std::process::Output {
    // ⟨TLS-478⟩ It says which packages are the repo's own: none here.
    std::fs::write(wt.join("Cargo.lock"), "package = []\n").unwrap();
    crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/seed-target"))
        .arg(wt)
        .arg("--from")
        .arg(src)
        .env("TARGET_HEAL_TEST", "1")
        .env("TARGET_HEAL_BOOT_ID", SEED_BOOT)
        .output()
        .expect("spawn bash scripts/seed-target")
}

/// TLS-08: `scripts/seed-target` copies a warm build folder into a new
/// worktree, minus `flycheck0` and `tmp`, or leaves nothing behind (a half
/// copy would make cargo trust stale units). Two cases:
/// - source and worktree in the same temp folder: where it has reflinks the
///   copy holds the dependency and not the skipped folders, and a second run
///   refuses the existing `target/`; where it has none, as below.
/// - source on `/dev/shm` (its own tmpfs), so a reflink copy always fails:
///   exit 1 and no `target/`.
///
/// Mutation (2026-11-11): drop the `rm -rf "$dst"` on a failed copy -> the
/// `/dev/shm` case leaves an empty `target/` and fails. (The first version of
/// this test had only the same-folder case; that break passed it, because
/// this machine's `/tmp` has reflinks.) ⟨TLS-308⟩ The copy is staged beside the
/// worktree and published in one rename since (target_heal.py `seed`); its
/// trust rules are pinned in `target_heal::seed_*`.
#[cfg(unix)]
#[test]
fn seed_target_copies_all_or_nothing() {
    let src = tempfile::tempdir().unwrap();
    warm_target(&src);
    let wt = tempfile::tempdir().unwrap();
    let dst = wt.path().join("target");
    let out = seed_target(wt.path(), src.path());
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    match out.status.code() {
        Some(0) => {
            assert!(dst.join("debug/deps/a.rlib").is_file(), "{text}");
            assert!(!dst.join("flycheck0").exists(), "{text}");
            assert!(!dst.join("tmp").exists(), "{text}");
            let again = seed_target(wt.path(), src.path());
            assert_eq!(again.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&again.stderr).contains("exists"));
        }
        Some(1) => assert!(!dst.exists(), "a failed seed left {dst:?}: {text}"),
        other => panic!("exit {other:?}: {text}"),
    }

    let shm = std::path::Path::new("/dev/shm");
    if !shm.is_dir() {
        return;
    }
    let src = tempfile::tempdir_in(shm).unwrap();
    warm_target(&src);
    let wt = tempfile::tempdir().unwrap();
    let dst = wt.path().join("target");
    let out = seed_target(wt.path(), src.path());
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(!dst.exists(), "a failed seed left {dst:?}: {text}");
}

/// ⟨TLS-308 r2, sol⟩ No default source (a git checkout with no `target/`) is a cold
/// build like no qualifying profile: it says so and exits 0, publishing nothing;
/// a missing `--from` folder is still a refusal (exit 1).
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[cfg(unix)]
#[test]
fn seed_target_with_no_default_source_is_a_cold_build() {
    let wt = tempfile::tempdir().unwrap();
    crate::git::run(wt.path(), &["init", "-q"]);
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/seed-target"))
        .arg(wt.path())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("nothing seeded: no current-boot clean source; the first build is cold"),
        "{text}"
    );
    assert!(!wt.path().join("target").exists(), "{text}");
    let out = seed_target(wt.path(), &wt.path().join("no-such-target"));
    assert_eq!(out.status.code(), Some(1));
}

/// `cdo-gate --product-paths` (the rule alone): the changed paths that can
/// reach the `alsem` binary.
fn product_paths(paths: &[&str]) -> Vec<String> {
    use std::io::Write;
    let mut child = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg("--product-paths")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn bash scripts/cdo-gate");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{}\n", paths.join("\n")).as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

/// TLS-20: `cdo-gate` skips its speed phase only when the diff touches no
/// product code, by an allow-list of paths never compiled into `alsem`.
/// Both ways: tests, docs, scripts, the nextest config and the CHANGELOG
/// select none (the phase is skipped); `src/`, `crates/`, `Cargo.*`,
/// `scripts/cdo-speed` itself and an unknown top-level file each select
/// themselves (the phase runs). And a run that skipped it says so in its
/// summary, never as a plain PASS.
///
/// Mutation: `src/*` added to the allow-list -> the `src/` path is not
/// selected and the test fails. TLS-200 r1 (2026-12-04, red, then green on
/// revert): the catch-all arm's `printf '%s\n'` back to `echo` ->
/// a file named `-n` prints nothing.
#[cfg(unix)]
#[test]
fn cdo_gate_skips_speed_only_when_no_product_code_changed() {
    let never = [
        "tests/cli/x.rs",
        "tests/tooling/x.rs",
        "tests/r4-goldens/a.json",
        "docs/superpowers/notes/n.md",
        "scripts/ci-steps",
        ".config/nextest.toml",
        "CHANGELOG.md",
    ];
    assert!(
        product_paths(&never).is_empty(),
        "{:?}",
        product_paths(&never)
    );
    for p in [
        "src/engine/l5/digest.rs",
        "crates/al-syntax/src/lower/mod.rs",
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        ".cargo/config.toml",
        "scripts/cdo-speed",
        // TLS-190: the suspend reader decides cdo-speed's VOID.
        "scripts/suspend_log.py",
        "README.md",
        // TLS-200 review r1 (sol): `echo -n` printed nothing for it.
        "-n",
    ] {
        let mut mixed: Vec<&str> = never.to_vec();
        mixed.push(p);
        assert_eq!(product_paths(&mixed), vec![p.to_string()], "{p}");
    }
    // A run folder that skipped the phase (written by hand, as the gate does).
    let run = tempfile::tempdir().unwrap();
    std::fs::write(run.path().join("split-impact"), "").unwrap();
    std::fs::write(
        run.path().join("speed-skipped"),
        "diff touches no product code\n",
    )
    .unwrap();
    for p in [
        "program_resolve_harness",
        "lsp",
        "l4_summary_differential",
        "lib_cdo",
        "output_cdo",
        "output_cdo_impact",
    ] {
        std::fs::write(run.path().join(format!("{p}.status")), "0 1\n").unwrap();
        std::fs::write(
            run.path().join(format!("{p}.log")),
            "    1 test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n",
        )
        .unwrap();
    }
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(format!("--summary={}", run.path().display()))
        .output()
        .expect("spawn bash scripts/cdo-gate");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("speed: skipped, diff touches no product code"),
        "{text}"
    );
    assert!(
        text.contains("PASS (behaviour only: speed skipped, diff touches no product code)"),
        "{text}"
    );
    assert!(
        !text.contains("cdo-gate: PASS\n"),
        "never a plain PASS: {text}"
    );
}

/// TLS-200: the gate skips its speed phase only on a diff it read WHOLE.
/// `cdo-gate --speed-skip` (the decision alone) runs from a copy of the script
/// in a scratch repository (a `master` with `src/a.rs` and `docs/x.md`, a
/// branch `work` off it), with a `git` shim first on `PATH` that fails the git
/// subcommand named in `FAIL_GIT`:
/// - a product commit, an untracked docs file and a failing `git diff`: the
///   speed phase runs (the `ls-files` after the failed diff listed only the
///   docs file, which read as "no product code");
/// - review r1 (Fable): a docs-only commit, an untracked `src/b.rs` and a
///   failing `git ls-files`: it runs;
/// - a committed `git mv src/a.rs docs/a.rs` with rename detection on: it runs
///   (the diff showed only `docs/a.rs`);
/// - review r1 (sol): a moved submodule under `crates/` (a gitlink, the inner
///   repository's new commit not committed outside) beside a docs commit, with
///   `diff.ignoreSubmodules=all`: it runs; and an untracked top-level file whose
///   name is one newline (command substitution strips it to nothing): it runs;
/// - controls: the first branch with a working `git diff` runs it, and a
///   docs-only commit skips it.
///
/// Then the FULL gate (the copy, with its sibling scripts, a stub `cdo-speed`
/// and a `cargo` that fails the build) on the docs-only branch and on the
/// failing diff: the gate's own call of the decision (sol r1), skipped and
/// said in the first, not in the second.
///
/// Mutations (2026-12-03, each red, then green on revert): the `|| return 1`
/// after `changed_paths`' `git diff` dropped -> the failing diff prints the
/// skip reason; its `--no-renames` dropped -> the rename does. Review r1
/// (2026-12-04, each red, then green on revert): `ls-files ... ||
/// return 1` made `|| true` -> the failing ls-files prints it;
/// `--ignore-submodules=none` dropped from the diff -> the submodule does; the
/// decision back on `[[ -z "$(product_paths ...)" ]]` -> the newline name
/// does; the full gate's `speed_skipped=$(speed_skip_reason)` made `""` ->
/// the docs-only gate run times speed.
#[cfg(unix)]
#[test]
fn cdo_gate_keeps_speed_when_its_diff_is_incomplete() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = |p: std::path::PathBuf, body: &str| {
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    exe(
        bin.join("git"),
        "#!/bin/sh\nfor a in \"$@\"; do\n  [ -n \"$FAIL_GIT\" ] && [ \"$a\" = \"$FAIL_GIT\" ] && { echo 'fatal: shim' >&2; exit 128; }\ndone\nPATH=\"$REAL_PATH\" exec git \"$@\"\n",
    );
    // The full gate's build fails at once (the gate then stops).
    exe(bin.join("cargo"), "#!/bin/sh\nexit 1\n");
    let real_path = std::env::var("PATH").unwrap_or_default();
    // The fixture repo's prose folder (named once, for scripts/gate-inert's scan).
    const PROSE: &str = "docs";
    let repo = |name: &str, change: &dyn Fn(&std::path::Path)| {
        let r = dir.path().join(name);
        std::fs::create_dir_all(r.join("scripts")).unwrap();
        std::fs::create_dir_all(r.join("src")).unwrap();
        std::fs::create_dir_all(r.join(PROSE)).unwrap();
        // The gate and what it runs before its build, committed in the base
        // (an untracked stub `cdo-speed` would itself count as product code).
        for s in [
            "cdo-gate",
            "cdo-slot",
            "require-rttime",
            "host-suspended",
            "suspend_log.py",
            "awake-clock",
            "mem-floor",
            "board",
            // TLS-199: the full gate sources it for clear_rewrite_switches.
            "build-entry",
            // TLS-308: the full gate's heal_target runs it.
            "target_heal.py",
        ]
        .into_iter()
        .map(String::from)
        // ⟨TLS-349⟩ cdo-slot's whole compared set (cdo-speed: the stub below).
        .chain(crate::cdo_slot::slot_files())
        {
            std::fs::copy(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("scripts")
                    .join(&s),
                r.join("scripts").join(&s),
            )
            .unwrap();
        }
        exe(r.join("scripts/cdo-speed"), "#!/bin/sh\nexit 1\n");
        std::fs::write(r.join("src/a.rs"), "a\n").unwrap();
        std::fs::write(r.join(PROSE).join("x.md"), "x\n").unwrap();
        crate::git::run(&r, &["init", "-q", "-b", "master"]);
        crate::git::run(&r, &["config", "diff.renames", "true"]);
        crate::git::run(&r, &["add", "src", "scripts", PROSE]);
        crate::git::run(&r, &["commit", "-q", "-m", "base"]);
        crate::git::run(&r, &["checkout", "-q", "-b", "work"]);
        change(&r);
        r
    };
    let skip = |r: &std::path::Path, fail_git: &str| {
        let out = crate::clean_env::command("bash")
            .arg(r.join("scripts/cdo-gate"))
            .arg("--speed-skip")
            .current_dir(r)
            .env("PATH", format!("{}:{real_path}", bin.display()))
            .env("REAL_PATH", &real_path)
            .env("HOME", dir.path())
            .env("FAIL_GIT", fail_git)
            .output()
            .expect("spawn bash scripts/cdo-gate");
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let product_and_untracked_docs = repo("failing-diff", &|r| {
        std::fs::write(r.join("src/a.rs"), "a\nb\n").unwrap();
        crate::git::run(r, &["commit", "-q", "-a", "-m", "product"]);
        std::fs::write(r.join(PROSE).join("n.md"), "n\n").unwrap();
    });
    assert_eq!(
        skip(&product_and_untracked_docs, "diff"),
        "",
        "a failed diff"
    );
    assert_eq!(skip(&product_and_untracked_docs, ""), "", "control");
    let docs_and_untracked_product = repo("failing-ls-files", &|r| {
        std::fs::write(r.join(PROSE).join("x.md"), "x\ny\n").unwrap();
        crate::git::run(r, &["commit", "-q", "-a", "-m", "prose"]);
        std::fs::write(r.join("src/b.rs"), "b\n").unwrap();
    });
    assert_eq!(
        skip(&docs_and_untracked_product, "ls-files"),
        "",
        "a failed ls-files"
    );
    let moved = repo("rename", &|r| {
        crate::git::run(r, &["mv", "src/a.rs", &format!("{PROSE}/a.rs")]);
        crate::git::run(r, &["commit", "-q", "-m", "move"]);
    });
    assert_eq!(skip(&moved, ""), "", "a product file moved to prose");
    let submodule = repo("submodule", &|r| {
        let dep = r.join("crates/dep");
        std::fs::create_dir_all(&dep).unwrap();
        crate::git::run(&dep, &["init", "-q"]);
        std::fs::write(dep.join("f"), "1\n").unwrap();
        crate::git::run(&dep, &["add", "f"]);
        crate::git::run(&dep, &["commit", "-q", "-m", "1"]);
        crate::git::run(r, &["add", "crates/dep"]);
        crate::git::run(r, &["commit", "-q", "-m", "submodule"]);
        // The base: master holds the submodule at its first commit.
        crate::git::run(r, &["branch", "-f", "master", "HEAD"]);
        crate::git::run(r, &["config", "diff.ignoreSubmodules", "all"]);
        std::fs::write(dep.join("f"), "2\n").unwrap();
        crate::git::run(&dep, &["commit", "-q", "-a", "-m", "2"]);
        std::fs::write(r.join(PROSE).join("x.md"), "x\ny\n").unwrap();
        crate::git::run(r, &["commit", "-q", "-a", "-m", "prose"]);
    });
    assert_eq!(skip(&submodule, ""), "", "a moved submodule");
    let newline_name = repo("newline-name", &|r| {
        std::fs::write(r.join(PROSE).join("x.md"), "x\ny\n").unwrap();
        crate::git::run(r, &["commit", "-q", "-a", "-m", "prose"]);
        std::fs::write(r.join("\n"), "n\n").unwrap();
    });
    assert_eq!(skip(&newline_name, ""), "", "a file named by a newline");
    let docs_only = repo("prose-only", &|r| {
        std::fs::write(r.join(PROSE).join("x.md"), "x\ny\n").unwrap();
        crate::git::run(r, &["commit", "-q", "-a", "-m", "prose"]);
    });
    assert_eq!(skip(&docs_only, ""), "diff touches no product code\n");

    // The full gate: it reaches the decision, then fails its (stub) build.
    let gate = |r: &std::path::Path, fail_git: &str| {
        let target = dir.path().join(format!(
            "{}-target-{fail_git}",
            r.file_name().unwrap().to_string_lossy()
        ));
        let ws = tempfile::tempdir().unwrap();
        let mut cmd = crate::clean_env::command("bash");
        crate::cdo_slot::owned(&mut cmd)
            .arg(r.join("scripts/cdo-gate"))
            .arg(ws.path())
            .current_dir(r)
            .env("PATH", format!("{}:{real_path}", bin.display()))
            .env("REAL_PATH", &real_path)
            .env("HOME", dir.path())
            .env("FAIL_GIT", fail_git)
            .env("CARGO_TARGET_DIR", &target)
            // A slot of its own (TLS-60): never the tentacle's real one.
            .env("CDO_SLOT_DIR", target.join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_PRESUBMIT_DIR", target.join("presubmit"));
        let out = crate::on_host(&mut cmd, "x86_64")
            .output()
            .expect("spawn bash scripts/cdo-gate");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(1), "the stub build fails: {text}");
        let runs: Vec<_> = std::fs::read_dir(target.join("cdo-gate-logs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(runs.len(), 1, "{runs:?}");
        (text, runs[0].join("speed-skipped").exists())
    };
    let (text, skipped) = gate(&docs_only, "");
    assert!(skipped, "{text}");
    assert!(
        text.contains("speed: skipped, diff touches no product code"),
        "{text}"
    );
    let (text, skipped) = gate(&product_and_untracked_docs, "diff");
    assert!(!skipped, "{text}");
    assert!(!text.contains("speed: skipped"), "{text}");
    assert!(
        !text.contains("SPEED AND MEMORY WERE NOT CHECKED"),
        "{text}"
    );
}

/// A stub `alsem` MCP server for cdo-speed: it answers every call at once,
/// except its first (`build`, the model build), which burns `STUB_BUILD_S`
/// seconds of CPU, 50 % more when it is the second server of its pair to
/// build (a shared counter in `STUB_DIR`): the "second side builds slower
/// under load" bias of TLS-65, made deterministic. ⟨TLS-111⟩ It publishes user
/// cycles beside instructions (3e9 per CPU second burned, at a steady clock);
/// STUB_SLOW_HEAD, STUB_CPI_HEAD, STUB_SYS_HEAD, STUB_SECOND_FACTOR,
/// STUB_BUILD_HEAD_BY_PASS, STUB_TESTS_HEAD_BY_PASS and
/// STUB_TESTS_HEAD_SLEEP_BY_PASS (and STUB_TESTS_HEAD_PASS, TLS-182) shape
/// head's cost, STUB_SLEEP_S, STUB_EXTRA_S and STUB_BUILD_SLEEP_BY_PASS both
/// sides' (see the code).
#[cfg(target_os = "linux")]
const SPEED_STUB: &str = r#"#!/usr/bin/env python3
import fcntl, json, os, sys, time
# ENG-110 r2: STUB_IR_DEAD: a server started for cdo-speed's IR rows (the cache on) reads
# `initialize`, closes its stdin and answers it, so cdo-speed's next write hits a closed pipe
# (BrokenPipeError, an OSError that is neither CallFailed nor SystemExit).
if os.environ.get("STUB_IR_DEAD") and os.environ.get("ALSEM_IR_CACHE") == "on":
    first = json.loads(sys.stdin.readline())
    # TLS-323: `refuse`: it refuses `initialize`, and says whether the run already had its
    # result when its stdin closed (the latest: cdo-speed's own end).
    if os.environ["STUB_IR_DEAD"] == "refuse":
        print(json.dumps({"jsonrpc": "2.0", "id": first["id"], "error": {}}), flush=True)
        sys.stdin.read()
        state = os.environ["STUB_DIR"]
        with open(os.path.join(state, "ir-closed"), "w") as f:
            f.write("late" if os.path.exists(os.path.join(state, "out/speed.json")) else "in time")
        sys.exit(0)
    os.close(0)
    print(json.dumps({"jsonrpc": "2.0", "id": first["id"], "result": {}}), flush=True)
    time.sleep(5)
    sys.exit(0)
# TLS-190: STUB_SLEEP_AT_START: the first server to start appends a suspend line
# of this second to the fake host suspend log (CDO_SLEEP_LOG, kraken's format):
# a suspend after the timing began and before its first timed call.
if os.environ.get("STUB_SLEEP_AT_START"):
    mark = os.path.join(os.environ["STUB_DIR"], "slept-at-start")
    if not os.path.exists(mark):
        open(mark, "w").close()
        t = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        with open(os.environ["CDO_SLEEP_LOG"], "a") as f:
            f.write(json.dumps({"suspended": t, "resumed": t, "seconds": 0, "kind": "suspend"}) + "\n")
calls = 0
# TLS-126: the IR cache report (ALSEM_IR_CACHE_REPORT), as the engine writes it
# (src/program/ir_cache/report.rs): a `start` line at the first build, an `end`
# line with counters when the process holding the cache exits. That is the
# engine CHILD, a descendant of the server: here a child forked at the first
# build, whose pid both lines carry; it writes `end` 0.1 s after the server is
# gone (cdo-speed's close must wait for the server's descendants). One fork, not
# two: a double-forked grandchild is reparented at once, so close() would never
# list it and its `end` would race the report check. Its zombie (on a host whose
# init does not reap) costs nothing: close() skips zombies (`running`). A cache
# folder this stub filled before gives disk hits (a warm build); an empty one
# gets a publish. STUB_IR_NO_REPORT: no report.
report = None if os.environ.get("STUB_IR_NO_REPORT") else os.environ.get("ALSEM_IR_CACHE_REPORT")
def report_line(v):
    with open(report, "a") as f:
        f.write(json.dumps(v) + "\n")
def report_child(counters):
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(w)
        os.close(0)
        os.close(1)
        while os.read(r, 1):  # EOF: the server exited (it held `w`)
            pass
        time.sleep(0.1)
        report_line({"event": "end", "pid": os.getpid(), "counters": counters})
        os._exit(0)
    os.close(r)
    report_line({"event": "start", "pid": pid})
    return w
def extra_s(n, var="STUB_EXTRA_S"):
    # STUB_EXTRA_S=b:h[,b:h...] (TLS-126): the judged calls (build, warm-tests)
    # of base and head burn b and h seconds more in warm-up pass n (one entry:
    # every pass): the 10 ms ticks a CPU reading can be off by, made deterministic.
    # TLS-182: STUB_BUILD_SLEEP_BY_PASS, the same shape: the build's wall-only
    # seconds per side and pass (a real build's wall is not its CPU).
    spec = os.environ.get(var)
    if not spec:
        return 0.0
    passes = spec.split(",")
    return float(passes[n % len(passes)].split(":")[1 if head else 0])
# TLS-171: this call's user and system seconds as the stub means them, declared
# in its answer (`stubUserS`, `stubSysS`): cdo-speed's stub clock takes them in
# place of /proc, where the real burn drifts under host load. The real burn
# stays: without the stub clock (a control) /proc is read.
declared_user = declared_sys = 0.0
declared_ns = 0  # every call's declared CPU so far, for the stub perf (cpuns.<pid>)
# STUB_BURN_SKEW=x: the real burns (user and kernel) take x times what is declared,
# as host load skews /proc: a verdict that followed /proc would move.
skew = float(os.environ.get("STUB_BURN_SKEW", "1"))
def burn(seconds):
    global declared_user
    declared_user += seconds
    # TLS-143: STUB_BURN_ITERS=<n>: a fixed n loop turns per declared second
    # instead, so the REAL perf counts the same instructions whatever the
    # host's clock (a timed burn's count follows the clock).
    if os.environ.get("STUB_BURN_ITERS"):
        for _ in range(int(seconds * skew * float(os.environ["STUB_BURN_ITERS"]))):
            pass
        return
    # User time (TLS-111: the clock is cycles per USER second): a pure loop
    # between reads, since reading the CPU clock is a system call.
    end = os.times().user + seconds * skew
    while os.times().user < end:
        for _ in range(20000):
            pass
def made_before(name):
    # How many servers made this call before this one (n % 2 == 1: this server
    # is the second of its pair; n // 2: the warm-up pass, for warm-tests).
    with open(os.path.join(os.environ["STUB_DIR"], name), "a+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.seek(0)
        n = len(f.read())
        f.write("x")
    return n
head = os.path.basename(sys.argv[0]) == "alsem-head"
# TLS-111: STUB_SLOW_HEAD: head's clock is lower (more CPU, the same cycles);
# STUB_CPI_HEAD: head needs more cycles (more CPU and cycles, the same clock).
slow = float(os.environ.get("STUB_SLOW_HEAD", "1")) if head else 1.0
# STUB_SYS_HEAD's read buffer, 4 MiB touched in every server (equal peak RSS).
ballast = bytearray(b"\x01") * (1 << 22)
# TLS-172: the peak this server declares (`stubPeakKiB`, which cdo-speed's stub
# clock takes in place of VmHWM): a fixed base plus the ballast, the same on
# both sides, plus STUB_PEAK_HEAD_KIB on head (declared, not allocated).
peak_kib = 12288 + len(ballast) // 1024 + (
    int(os.environ.get("STUB_PEAK_HEAD_KIB", "0")) if head else 0)
cpi = float(os.environ.get("STUB_CPI_HEAD", "1")) if head else 1.0
live = os.path.join(os.environ["STUB_DIR"], "live")
os.makedirs(live, exist_ok=True)
me = os.path.join(live, str(os.getpid()))
# TLS-171: the declared CPU so far (none yet), so the stub perf's first reading
# is the declared one, not /proc's.
with open(os.path.join(os.environ["STUB_DIR"], f"cpuns.{os.getpid()}"), "w") as f:
    f.write("0")
def start_time(pid):
    # The process's start time (proc(5) field 22), or None when it is gone.
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return None
def marker(p):
    # A live/ marker's start time, or None when it is gone (TLS-172, Fable r2
    # on TLS-171: removed between the listing and this read).
    try:
        return open(os.path.join(live, p)).read()
    except OSError:
        return None
def another_alive():
    # TLS-79: another server holds a built model (it registers itself once its
    # own build is done, review r1, sol: a started server holds none yet).
    # A marker whose process is gone (killed) does not count (review r1, Fable),
    # nor one whose pid a new process took (TLS-171: the marker holds its
    # server's start time, as cdo-speed's `running` checks a pid).
    return any(p != str(os.getpid()) and start_time(p) is not None
               and start_time(p) == marker(p)
               for p in os.listdir(live))
# TLS-190: STUB_CLOCK_AT_START=<side>:<s>: the first server of <side> to start
# raises the suspended reading (CDO_HOST_SUSPENDED_FILE) by <s>: a clock-seen
# suspend at an exact point, no PAD (base's first server starts after the
# timing began and before its first timed call; head's after base's build).
spec = os.environ.get("STUB_CLOCK_AT_START", "")
if spec and spec.split(":")[0] == ("head" if head else "base"):
    mark = os.path.join(os.environ["STUB_DIR"], "clock-at-start")
    if not os.path.exists(mark):
        open(mark, "w").close()
        path = os.environ["CDO_HOST_SUSPENDED_FILE"]
        now = float(open(path).read().split()[0])
        with open(path, "w") as f:
            f.write(str(now + float(spec.split(":")[1])))
# TLS-190: STUB_INIT_FAIL_HEAD: head's server refuses `initialize` (cdo-speed
# cannot run: SystemExit). STUB_FAIL_CALL_HEAD=N: head's N-th call (per server)
# exits 3 (a failed call: CallFailed). TLS-323: STUB_FAIL_CALL_BASE=N: base's.
fail_call = os.environ.get("STUB_FAIL_CALL_HEAD" if head else "STUB_FAIL_CALL_BASE")
# TLS-323: STUB_UNPLUG=<file>: a starting server writes 0 there: mains power lost
# after the gate is held and before the first timed call.
if os.environ.get("STUB_UNPLUG"):
    with open(os.environ["STUB_UNPLUG"], "w") as f:
        f.write("0")
# TLS-323: STUB_STRAY_S=<s>: a child of head's server lives on <s> seconds after it.
if head and os.environ.get("STUB_STRAY_S"):
    r, w = os.pipe()
    if os.fork() == 0:
        os.close(w)
        os.close(0)
        os.close(1)
        os.read(r, 1)  # EOF: the server exited (it holds `w`)
        time.sleep(float(os.environ["STUB_STRAY_S"]))
        os._exit(0)
    os.close(r)
for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    if msg.get("method") == "initialize" and head and os.environ.get("STUB_INIT_FAIL_HEAD"):
        print(json.dumps({"jsonrpc": "2.0", "id": msg["id"],
                          "error": {"code": -1, "message": "stub refuses"}}), flush=True)
        continue
    # TLS-311 r2: STUB_BAD_REPLY_HEAD: head's server answers `initialize` with a
    # line that is not JSON (cdo-speed: JSONDecodeError).
    if msg.get("method") == "initialize" and head and os.environ.get("STUB_BAD_REPLY_HEAD"):
        print("not json", flush=True)
        continue
    if msg.get("method") == "tools/call":
        calls += 1
        declared_user = declared_sys = 0.0
        # The warm-up's two judged calls: the model build (1st), 50 % slower
        # while another server is alive (the real cause, TLS-79), and the test
        # universe (6th, `warm-tests`), 50 % slower when it is the second of
        # its pair (a positional factor the flipped passes cancel, TLS-65).
        # TLS-111: the call's CPU seconds at a steady clock; its user cycles
        # follow them at 3 GHz (1e9 for a call that burns nothing).
        burned = 0.0
        # Wall-only seconds this call declares (`stubSleptS`): cdo-speed's stub
        # clock adds them to the call's CPU, so wall is exact under any host load.
        slept = 0.0
        work = 1.0  # head's extra work this call (instructions and cycles both)
        zero_instr = False
        if calls == 1 and report:
            mark = os.path.join(os.environ["ALSEM_IR_CACHE_DIR"], "stub-entry")
            if os.path.exists(mark):
                ir_counters = {"eligible_files": 3, "disk_hits": 3, "verified_hits": 0}
            else:
                open(mark, "w").close()
                ir_counters = {"eligible_files": 3, "published_packages": 1}
            # Held until this server exits: the child's signal to write `end`.
            ir_end_fd = report_child(ir_counters)
        if calls == 1:
            # TLS-111: STUB_BUILD_HEAD_BY_PASS=f1,f2,...: head's build does f<pass>
            # times the work in that warm-up pass (3 builds a pass: two timed,
            # one again, untimed). It wraps (TLS-182): the IR rows' builds after
            # the passes went past the list, and the stub died there.
            n = made_before("build")
            by_pass = os.environ.get("STUB_BUILD_HEAD_BY_PASS")
            if head and by_pass:
                work = float(by_pass.split(",")[(n // 3) % len(by_pass.split(","))])
            # STUB_INSTR_ZERO_BUILD_PASS=p: head's build in warm-up pass p
            # (0-based) retires no instruction (that one call goes uncounted).
            zero_instr = head and str(n // 3) == os.environ.get("STUB_INSTR_ZERO_BUILD_PASS")
            # TLS-111 review r5: STUB_BUILD_HEAD_PASS=slow:cpi:sys,... sets head's
            # build factors (as STUB_SLOW_HEAD, STUB_CPI_HEAD and STUB_SYS_HEAD) per
            # warm-up pass.
            b_slow, b_cpi = slow, cpi
            b_sys = float(os.environ.get("STUB_SYS_HEAD", "0"))
            spec = os.environ.get("STUB_BUILD_HEAD_PASS")
            if head and spec:
                # An extra pair (passes 3 and 4) repeats passes 1 and 2.
                passes = spec.split(",")
                b_slow, b_cpi, b_sys = map(float, passes[(n // 3) % len(passes)].split(":"))
            burned = (float(os.environ["STUB_BUILD_S"]) * (1.5 if another_alive() else 1.0)
                      * work * b_cpi) + extra_s(n // 3)
            burn(burned * b_slow)
            slept += extra_s(n // 3, "STUB_BUILD_SLEEP_BY_PASS")
            # STUB_HEAD_SLEEP_S (TLS-103): head's build waits this long, wall time
            # with no CPU, as a loaded host stretches it.
            if head:
                time.sleep(float(os.environ.get("STUB_HEAD_SLEEP_S", "0")))
                # TLS-111: STUB_SYS_HEAD=x: head's build also spends x times its
                # CPU seconds in the kernel (reading /dev/zero: no user time).
                sys_s = burned * b_sys
                declared_sys += sys_s
                if sys_s > 0:
                    # Into `ballast`, which every server holds: a buffer of
                    # head's own raised its peak RSS (memory x1.35), and 64 KiB
                    # reads spent ~15 % in user time (a false CLOCK).
                    fd = os.open("/dev/zero", os.O_RDONLY)
                    end = os.times().system + sys_s * skew
                    while os.times().system < end:
                        os.readv(fd, [ballast])
                    os.close(fd)
            # This server's start time (TLS-171), renamed into place whole.
            with open(me + ".tmp", "w") as f:
                f.write(start_time(os.getpid()))
            os.rename(me + ".tmp", me)
        if calls == 6:
            n = made_before("tests")
            # STUB_SECOND_FACTOR: the positional factor (default 1.5).
            factor = float(os.environ.get("STUB_SECOND_FACTOR", "1.5")) if n % 2 == 1 else 1.0
            # TLS-111: STUB_TESTS_HEAD_BY_PASS=f1,f2,...: head's warm-tests does
            # f<pass> times the work (CPU, cycles AND instructions: a real
            # slowdown, so no CLOCK/CPI label makes it advisory) in that pass.
            by_pass = os.environ.get("STUB_TESTS_HEAD_BY_PASS")
            if head and by_pass:
                work = float(by_pass.split(",")[n // 2])
            # TLS-182: STUB_TESTS_HEAD_PASS=slow:cpi,...: head's warm-tests
            # factors per pass (as STUB_BUILD_HEAD_PASS's for the build).
            t_slow, t_cpi = slow, cpi
            spec = os.environ.get("STUB_TESTS_HEAD_PASS")
            if head and spec:
                t_slow, t_cpi = map(float, spec.split(",")[n // 2].split(":"))
            burned = float(os.environ["STUB_BUILD_S"]) * factor * work * t_cpi + extra_s(n // 2)
            burn(burned * t_slow)
            # STUB_TESTS_HEAD_SLEEP_BY_PASS=s1,s2,...: head's warm-tests then
            # waits s<pass> seconds more (wall time only).
            sleeps = os.environ.get("STUB_TESTS_HEAD_SLEEP_BY_PASS")
            if head and sleeps:
                slept += float(sleeps.split(",")[n // 2])
        # TLS-111 review r3: STUB_ROUND_BURN_S=s: every round call (the 8th call
        # on: both servers of the last pass have made 7) burns s seconds, so the
        # round total (6 calls) is judged; STUB_ROUND_HEAD=slow:cpi,... gives
        # head's factors per round (as STUB_SLOW_HEAD and STUB_CPI_HEAD).
        if calls >= 8 and os.environ.get("STUB_ROUND_BURN_S"):
            r_slow = r_cpi = 1.0
            spec = os.environ.get("STUB_ROUND_HEAD")
            if head and spec:
                r_slow, r_cpi = map(float, spec.split(",")[(calls - 8) // 6].split(":"))
            burned = float(os.environ["STUB_ROUND_BURN_S"]) * r_cpi * cpi
            burn(burned * r_slow * slow)
            # TLS-219 review r1: STUB_ROUND_HEAD_SLEEP=s1,s2,...: head's round
            # calls in round k also wait s<k> seconds (wall time only).
            sleeps = os.environ.get("STUB_ROUND_HEAD_SLEEP")
            if head and sleeps:
                slept += float(sleeps.split(",")[(calls - 8) // 6])
        # STUB_UNCOVER_CALL=N: the stub perf's counters ran for half of head's
        # N-th call (per server): that call's count does not cover it.
        uncover = head and str(calls) == os.environ.get("STUB_UNCOVER_CALL")
        with open(os.path.join(os.environ["STUB_DIR"], f"cover.{os.getpid()}"), "w") as f:
            f.write("0.5" if uncover else "1")
        # TLS-130 review r3: STUB_PARTIAL_CALL=N: the stub perf prints head's
        # N-th call (per server) with its running % summed to 90 (counts whole).
        partial = head and str(calls) == os.environ.get("STUB_PARTIAL_CALL")
        with open(os.path.join(os.environ["STUB_DIR"], f"partial.{os.getpid()}"), "w") as f:
            f.write("1" if partial else "")
        # STUB_SLEEP_S: both sides' judged calls wait this long (wall time only),
        # so a wall ratio stays steady when load stretches the short CPU burn.
        if calls in (1, 6):
            slept += float(os.environ.get("STUB_SLEEP_S", "0"))
        cyc = os.path.join(os.environ["STUB_DIR"], f"cycles.{os.getpid()}")
        done = int(open(cyc).read()) if os.path.exists(cyc) else 0
        with open(cyc, "w") as f:
            f.write(str(done + int(burned * 3e9 if burned else 1e9)))
        # TLS-171: the declared CPU so far, the stub perf's running time (in place
        # of /proc), so a count covers its call exactly as cdo-speed reads it.
        declared_ns += int((declared_user + declared_sys) * 1e9)
        with open(os.path.join(os.environ["STUB_DIR"], f"cpuns.{os.getpid()}"), "w") as f:
            f.write(str(declared_ns))
        # TLS-83: this process's user-mode instructions so far, for the stub perf
        # (SPEED_PERF_STUB): 1e9 a call, times STUB_INSTR_HEAD on the head side.
        factor = 1.0
        if head:
            factor = float(os.environ.get("STUB_INSTR_HEAD", "1"))
            # STUB_INSTR_ZERO_CALL=N[,M...]: head's N-th call (per server) retires none.
            if str(calls) in os.environ.get("STUB_INSTR_ZERO_CALL", "").split(",") or zero_instr:
                factor = 0.0
            # TLS-104: STUB_SUSPEND_CALL=N: the host "sleeps" STUB_SUSPEND_S
            # during head's N-th call (per server): the reading cdo-speed takes
            # (CDO_HOST_SUSPENDED_FILE) rises while the call runs.
            if str(calls) == os.environ.get("STUB_SUSPEND_CALL"):
                path = os.environ["CDO_HOST_SUSPENDED_FILE"]
                now = float(open(path).read().split()[0])
                with open(path, "w") as f:
                    f.write(str(now + float(os.environ["STUB_SUSPEND_S"])))
        counter = os.path.join(os.environ["STUB_DIR"], f"instr.{os.getpid()}")
        done = int(open(counter).read()) if os.path.exists(counter) else 0
        with open(counter, "w") as f:
            f.write(str(done + int(1e9 * factor * work)))
        # STUB_PERF_EARLY (TLS-111 review r2): answer only once the stub perf
        # attached to this call has ended its counting on its own
        # (`perfdone.<pid>`), so cdo-speed always stops a perf whose end is under
        # way: deterministic. TLS-286: never by its /proc state: its leader shows
        # Z while its second thread still exits, and the stub then still runs.
        attached = os.path.join(os.environ["STUB_DIR"], f"perfpid.{os.getpid()}")
        if os.environ.get("STUB_PERF_EARLY") and os.path.exists(attached):
            mark = os.path.join(os.environ["STUB_DIR"], f"perfdone.{os.getpid()}")
            # TLS-171: a wait limit, 300 s (was 10): past it the server answered
            # with perf still counting (no count either way since TLS-286).
            end = time.monotonic() + 300
            try:
                stub = int(open(attached).read())
            except (OSError, ValueError):
                stub = None
            # Also leave once the stub perf is GONE (no /proc entry; a Z still
            # exits): one killed before it wrote its marker must not cost 300 s.
            while time.monotonic() < end and not os.path.exists(mark) \
                    and (stub is None or os.path.exists(f"/proc/{stub}")):
                time.sleep(0.01)
            # Consumed: the next call's perf, if any, writes its own.
            for f in (attached, mark):
                if os.path.exists(f):
                    os.remove(f)
        # STUB_PERF_FOREIGN_INT (TLS-286): a SIGINT not cdo-speed's ends the stub perf
        # mid-call (it dies by SIGINT, as our stop's would). Answer only once it is
        # reapable, a Z leader with no thread left in /proc/<pid>/task (or gone), so
        # cdo-speed's poll() at the stop always finds it ended: deterministic.
        if os.environ.get("STUB_PERF_FOREIGN_INT") and os.path.exists(attached):
            import signal
            stub = int(open(attached).read())
            os.remove(attached)
            os.kill(stub, signal.SIGINT)
            end = time.monotonic() + 300
            while time.monotonic() < end:
                try:
                    state = open(f"/proc/{stub}/stat").read().rsplit(")", 1)[1].split()[0]
                    if state in ("Z", "X") and os.listdir(f"/proc/{stub}/task") == [str(stub)]:
                        break
                except (OSError, IndexError):
                    break  # gone: reaped
                time.sleep(0.01)
        code = 3 if fail_call and str(calls) == fail_call else 0
        result = {"structuredContent": {"exitCode": code, "stdoutText": "ok", "stubSleptS": slept,
                                        "stubUserS": declared_user, "stubSysS": declared_sys,
                                        "stubPeakKiB": peak_kib}}
    else:
        result = {}
    # TLS-312: STUB_DEAD_AFTER_CALL_HEAD=N: head's server closes its stdin, then
    # answers its N-th call (per server) and exits: cdo-speed's next write to it is
    # a BrokenPipeError (a "cannot run" stop), as STUB_IR_DEAD.
    dead = head and msg.get("method") == "tools/call" \
        and str(calls) == os.environ.get("STUB_DEAD_AFTER_CALL_HEAD")
    if dead:
        os.close(0)
    print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}), flush=True)
    if dead:
        time.sleep(5)
        sys.exit(0)
if os.path.exists(me):
    os.remove(me)
"#;

/// ⟨TLS-83⟩ A stand-in `perf` (cdo-speed's CDO_SPEED_PERF test hook): the
/// probe (`... -- true`) reads a count; attached (`-p <pids> -o <file>`), it
/// writes, on SIGINT, how far the stub servers' published counters
/// (`$STUB_DIR/instr.<pid>`, and `cycles.<pid>` since TLS-111) moved since it
/// started, as `perf stat -x,` does on
/// a hybrid CPU (one core type `<not counted>`). It speaks perf's control FIFO
/// (`-D -1 --control fifo:<ctl>,<ack>`): it counts from `enable` and answers
/// `ack`; STUB_PERF_SLOW=<s> delays its counters between `enable` and `ack`, as
/// perf's event setup does. STUB_PERF_NONE: every attach
/// reads `<not counted>` on both. STUB_PERF_VANISH: it deletes itself after the
/// probe, so starting it for a call fails. STUB_PERF_NOACK: it never answers
/// `ack`. TLS-266: attached, it ends by itself once its parent (cdo-speed) is
/// gone or every attached pid is gone, wherever it waits, and says so in
/// `$STUB_DIR/perf-orphaned` (`stub_perf_ends_with_its_parent`;
/// `speed_with_stub` requires no such file: cdo-speed stops every perf it starts).
const SPEED_PERF_STUB: &str = r#"#!/usr/bin/env python3
import json, os, signal, sys, threading, time
# TLS-266: read first, to keep short the window in which the parent can die unseen.
parent = os.getppid()
a = sys.argv[1:]
def gone(pid):
    # Gone, or a zombie (its end not yet reaped).
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] in ("Z", "X")
    except (OSError, IndexError):
        return True
def orphan_watch(pids):
    # TLS-266: a killed cdo-speed sends no SIGINT, and the stub waited for ever
    # in its sleep loops or its FIFO open (one ran 2h18m). This thread covers
    # every wait, STUB_PERF_NOSTOP's too: it ends the stub once its parent is
    # gone, or every attached pid. Real `perf stat -p` ends then too, and the
    # servers end with cdo-speed, so this also ends a stub whose parent died
    # before `parent` was read (then `parent` is its adopter: init or a
    # subreaper, which /proc cannot tell from a real parent).
    # The file it writes fails speed_with_stub: cdo-speed must stop its perfs.
    while True:
        why = ("parent gone" if os.getppid() != parent
               else "attached pids gone" if all(gone(p) for p in pids) else None)
        if why:
            try:  # a failed write (STUB_DIR gone, disk full) must not keep the stub alive
                with open(os.path.join(os.environ["STUB_DIR"], "perf-orphaned"), "a") as f:
                    f.write(f"{os.getpid()} {why}\n")
            finally:
                os._exit(0)
        time.sleep(0.1)
def total(pids, kind="instr"):
    s = 0
    for p in pids:
        f = os.path.join(os.environ["STUB_DIR"], f"{kind}.{p}")
        if os.path.exists(f):
            s += int(open(f).read())
    return s
def cpu_ns(pids):
    # TLS-171: the stub servers' declared CPU (`cpuns.<pid>`, written from their
    # start), as cdo-speed's stub clock reads it; else from /proc.
    declared = [os.path.join(os.environ["STUB_DIR"], f"cpuns.{p}") for p in pids]
    if any(os.path.exists(f) for f in declared):
        return sum(int(open(f).read() or "0") for f in declared if os.path.exists(f))
    # The attached processes' CPU time (user + system) from /proc, in ns.
    s = 0
    for p in pids:
        try:
            f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
            s += int(f[11]) + int(f[12])
        except (OSError, IndexError, ValueError):
            pass
    return s * 1e9 / os.sysconf("SC_CLK_TCK")
def lines(n, c, run_ns=1e6, partial=False):
    # TLS-111: instructions and cycles per PMU, with perf's running time (ns:
    # the attached tasks' CPU time while counted, split over the PMUs, equal for
    # a PMU's events when nothing multiplexes) and running % (as real perf on a
    # hybrid split: whole percents whose sum passes 100). Attached (not the
    # probe): STUB_PERF_SPLIT=<share> puts that share of each count on
    # cpu_atom; STUB_PERF_MUX: cpu_core's cycles ran 10 % shorter than its
    # instructions (multiplexed); STUB_PERF_MUX_ATTACH=<n>: only on the run's
    # n-th attach (TLS-130). A PMU never run on reads `<not counted>` at 0 ns
    # and 0.00 %; STUB_PERF_PINNED_LOST: cpu_core's pinned group got no
    # counters (another pinned user): `<not counted>` at 0 ns and 100.00 %, as
    # the real perf prints it (TLS-130 review r1).
    probe = "--" in a
    if os.environ.get("STUB_PERF_NONE") and not probe:
        n = c = "<not counted>"
    split = 0.0 if probe else float(os.environ.get("STUB_PERF_SPLIT", "0"))
    mux = not probe and (os.environ.get("STUB_PERF_MUX")
                         or os.environ.get("STUB_PERF_MUX_ATTACH") == str(attach_no))
    # TLS-143: with `-v`, perf's `<event>: <count> <enabled> <running>` lines
    # first (enabled ns = running ns over the running share; a PMU never run on
    # was enabled for the tasks' time, a pinned group without counters never).
    out = verbose = ""
    for pmu, share in (("cpu_core", 1 - split), ("cpu_atom", split)):
        for kind, v in (("instructions", n), ("cycles", c)):
            lost = not probe and os.environ.get("STUB_PERF_PINNED_LOST") and pmu == "cpu_core"
            nc = share == 0 or isinstance(v, str) or lost
            val = "<not counted>" if nc else int(round(v * share))
            mux_f = 0.9 if mux and pmu == "cpu_core" and kind == "cycles" else 1
            ns = 0 if nc else int(run_ns * share * mux_f)
            pct = 100 if lost else 0 if nc else 100 if share == 1 else int(120 * share)
            if partial and not nc:
                pct = 90 if share == 1 else int(90 * share)  # summed: 90 (STUB_PARTIAL_CALL)
            ena = 0 if lost else int(run_ns) if nc else ns * 100 // pct
            verbose += f"{pmu}/{kind}/u: {0 if nc else val} {ena} {ns}\n"
            out += f"{val},,{pmu}/{kind}/u,{ns},{pct:.2f},,\n"
    return (verbose if "-v" in a else "") + out
if "--" in a:
    sys.stderr.write(lines(1000, 2000))
    if os.environ.get("STUB_PERF_VANISH"):
        os.remove(sys.argv[0])  # gone after the probe: every attach then fails to start
    sys.exit(0)
out = a[a.index("-o") + 1]
pids = a[a.index("-p") + 1].split(",")
threading.Thread(target=orphan_watch, args=(pids,), daemon=True).start()
with open(os.path.join(os.environ["STUB_DIR"], "perf-attaches"), "a") as f:
    f.write(pids[0] + "\n")  # the server's pid (cdo-speed lists it first)
with open(os.path.join(os.environ["STUB_DIR"], "perf-attaches")) as f:
    attach_no = len(f.read().splitlines())
# Every attach's arguments, one JSON list a line (TLS-130 review r1: what
# `Server._instr_start` really passes, `-e` included).
with open(os.path.join(os.environ["STUB_DIR"], "perf-argv"), "a") as f:
    f.write(json.dumps(a) + "\n")
# This perf's pid, for the server's STUB_PERF_EARLY wait.
with open(os.path.join(os.environ["STUB_DIR"], f"perfpid.{pids[0]}"), "w") as f:
    f.write(str(os.getpid()))
# perf's `-D -1 --control fifo:<ctl>,<ack>`: counting starts at `enable`, then
# `ack` (cdo-speed waits for it before the call). STUB_PERF_SLOW: slow counters.
assert a[a.index("-D") + 1] == "-1", a
ctl, ack = a[a.index("--control") + 1].split(":", 1)[1].split(",")
start = cstart = tstart = 0
def stop(*_):
    with open(out, "w") as f:
        # STUB_PERF_EARLY writes a fixed positive count: one measured right
        # after the ack can be 0, which a reader may not take for a count, so a
        # break that reads the early output could pass (TLS-83 r3, sol).
        if os.environ.get("STUB_PERF_EARLY"):
            f.write(lines(1000000, 2000000))
        else:
            # TLS-111 review r2: the counters ran for the tasks' CPU time (at
            # least 1 ms: a count never runs 0 ns); STUB_PERF_COVER=<f>: only f
            # of it (counters that missed part of the call).
            ran = (cpu_ns(pids) - tstart) * float(os.environ.get("STUB_PERF_COVER", "1"))
            # The server's own factor for this call (STUB_UNCOVER_CALL).
            cover = os.path.join(os.environ["STUB_DIR"], f"cover.{pids[0]}")
            if os.path.exists(cover):
                ran *= float(open(cover).read() or "1")
            # The server's STUB_PARTIAL_CALL mark for this call (TLS-130 r3).
            mark = os.path.join(os.environ["STUB_DIR"], f"partial.{pids[0]}")
            partial = os.path.exists(mark) and open(mark).read() == "1"
            f.write(lines(total(pids) - start, total(pids, "cycles") - cstart, max(ran, 1e6),
                          partial))
    if os.environ.get("STUB_PERF_EARLY"):
        return
    # TLS-286: as real `perf stat` stopped by SIGINT, it dies by SIGINT.
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    os.kill(os.getpid(), signal.SIGINT)
# Installed before the `ack` (review r1, sol): a fast call may SIGINT us at once.
# STUB_PERF_NOSTOP: SIGINT does nothing (a perf hanging at its stop).
signal.signal(signal.SIGINT, signal.SIG_IGN if os.environ.get("STUB_PERF_NOSTOP") else stop)
with open(ctl) as c:
    assert c.readline().strip() == "enable"
    # Like perf, the counters come up some time after `enable`; only the `ack`
    # says they run. STUB_PERF_NOACK: never.
    time.sleep(float(os.environ.get("STUB_PERF_SLOW", "0")))
    while os.environ.get("STUB_PERF_NOACK"):
        time.sleep(0.05)
    start, cstart, tstart = total(pids), total(pids, "cycles"), cpu_ns(pids)
    with open(ack, "w") as k:
        k.write("ack\n")
# STUB_PERF_EARLY: it ends right after the `ack`, with valid output (a count of
# only part of the call). TLS-286: its end is still under way when cdo-speed
# stops it, as a real perf exiting on its own is until its last thread is gone
# (not yet reapable, so poll() says alive): the server answers once the output
# is written (`perfdone.<server pid>`), and a SIGINT then changes nothing, it
# exits 0. orphan_watch ends it if no SIGINT comes.
if os.environ.get("STUB_PERF_EARLY"):
    stop()
    signal.signal(signal.SIGINT, lambda *_: os._exit(0))
    with open(os.path.join(os.environ["STUB_DIR"], f"perfdone.{pids[0]}"), "w") as f:
        f.write(str(os.getpid()))
while True:
    time.sleep(0.05)
"#;

/// ⟨TLS-126 sol r1⟩ Runs `python3 <argv>` (cdo-speed) as a child subreaper:
/// the stub's IR report child outlives its server by design, and on a host
/// whose init does not reap it would stay a zombie. Orphans come here; once
/// cdo-speed exits, this waits (up to 60 s) for every one left and reaps it,
/// then says on stderr `stub-reaper: reaped N orphan(s), M left` (M: children
/// still not reaped, which `speed_with_stub` requires to be 0), and kills and
/// reaps those, so a failing run leaves nothing behind. It exits with
/// cdo-speed's code, or by its signal.
///
/// Proof (2026-11-25): the reaping loop skipped -> "stub-reaper: reaped 0
/// orphan(s), 5 left" and the cross-row run red; restored, green.
#[cfg(target_os = "linux")]
const STUB_REAPER: &str = r#"
import ctypes, glob, os, signal, subprocess, sys, time
if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
    sys.exit(f"stub-reaper: prctl: errno {ctypes.get_errno()}")
rc = subprocess.call([sys.executable, *sys.argv[1:]])
def children():
    out = []
    for f in glob.glob(f"/proc/{os.getpid()}/task/*/children"):
        out += open(f).read().split()
    return out
# TLS-172: STUB_REAPER_WAIT_S, a wait limit (speed_with_stub: 600 s).
reaped, end = 0, time.monotonic() + float(os.environ.get("STUB_REAPER_WAIT_S", "60"))
while time.monotonic() < end:
    try:
        pid, _ = os.waitpid(-1, os.WNOHANG)
    except ChildProcessError:
        break
    if pid:
        reaped += 1
    else:
        time.sleep(0.05)
left = children()
print(f"stub-reaper: reaped {reaped} orphan(s), {len(left)} left", file=sys.stderr)
# Counted as a failure above; then every child this subreaper has, adopted ones
# included (a grandchild comes here when its parent is killed), is killed and
# reaped until there is none (ECHILD), so none outlives the test or holds the
# pipes it reads.
while True:
    for pid in children():
        try:
            os.kill(int(pid), signal.SIGKILL)
        except OSError:
            pass
    try:
        pid, _ = os.waitpid(-1, os.WNOHANG)
    except ChildProcessError:
        break
    if not pid:
        time.sleep(0.01)
if rc < 0:
    signal.signal(-rc, signal.SIG_DFL)
    os.kill(os.getpid(), -rc)
sys.exit(rc)
"#;

#[cfg(target_os = "linux")]
fn speed_with_stub(
    dir: &std::path::Path,
    load: &str,
    extra: &[&str],
    env: &[(&str, &str)],
) -> (Option<i32>, String) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed");
    speed_with_stub_of(dir, script.as_ref(), "x86_64", load, extra, env)
}

/// ⟨TLS-483⟩ cdo-speed itself refuses a timing inside a build-host run, however it was started.
#[cfg(target_os = "linux")]
#[test]
fn speed_times_nothing_in_a_build_host_run() {
    let dir = tempfile::tempdir().unwrap();
    let env = [("ALSEM_BUILD_HOST_RUN", "20261223T000000Z-l1-1")];
    let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("a scripts/build-host run times nothing"),
        "{text}"
    );
    // A build goes on to its own checks (this one names no commit).
    let (_, text) = speed_with_stub(dir.path(), "1.0", &["--warm", "no-such-rev"], &env);
    assert!(text.contains("no-such-rev"), "{text}");
    assert!(!text.contains("times nothing"), "{text}");
}

/// ⟨TLS-323⟩ [`speed_with_stub`] with the cdo-speed at `script`, on a host whose `uname -m`
/// says `machine`.
#[cfg(target_os = "linux")]
pub(crate) fn speed_with_stub_of(
    dir: &std::path::Path,
    script: &std::path::Path,
    machine: &str,
    load: &str,
    extra: &[&str],
    env: &[(&str, &str)],
) -> (Option<i32>, String) {
    use std::os::unix::fs::PermissionsExt;
    let stub = dir.join("alsem");
    std::fs::write(&stub, SPEED_STUB).unwrap();
    let reaper = dir.join("stub-reaper.py");
    std::fs::write(&reaper, STUB_REAPER).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    // TLS-83: head runs under its own name, so the stub can tell the sides apart.
    let head = dir.join("alsem-head");
    if !head.exists() {
        std::os::unix::fs::symlink(&stub, &head).unwrap();
    }
    let state = dir.join(format!("state-{}", extra.join("-")));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(dir.join("loadavg"), load).unwrap();
    // TLS-171: no suspend unless a test passes its own reading: server1 is a
    // laptop that sleeps when moved, and a real suspend adds a label to the
    // verdict line tests compare. Its own name: a test's `suspended` stays its own.
    std::fs::write(dir.join("suspended-default"), "0").unwrap();
    // A calm machine unless a test passes its own pressure file.
    std::fs::write(
        dir.join("pressure"),
        "some avg10=1.00 avg60=1.00 avg300=1.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
    )
    .unwrap();
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let mut cmd = crate::clean_env::command("python3");
    private_slot(&mut cmd, dir);
    cmd.arg(&reaper)
        .arg(script)
        .arg(&ws)
        .args(["--base-exe"])
        .arg(&stub)
        .arg("--head-exe")
        .arg(&head)
        .args(["--rounds", "1", "--max-rounds", "1", "--out"])
        .arg(state.join("out"))
        .args(extra)
        .env("ALSEM_SPEED_CACHE", dir.join("cache"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .env("STUB_DIR", &state)
        .env("STUB_BUILD_S", "0.4")
        .env("CDO_SPEED_WARM_MIN_SECONDS", "0.2")
        .env("CDO_SPEED_LOADAVG_FILE", dir.join("loadavg"))
        .env("CDO_SPEED_PRESSURE_FILE", dir.join("pressure"))
        .env("CDO_SPEED_HOST_PRESSURE_FILE", dir.join("pressure"))
        .env("CDO_SPEED_CALM_PRESSURE", "25")
        // TLS-103: a stub clock. The stub servers burn exact CPU, but their
        // wall time is the host's: under load a stub build read x1.78 against
        // the 1.6 wall limit and failed a test about instruction counts. With
        // wall taken as CPU, a stub run's verdict no longer depends on the
        // host. (A test may still pass its own value in `env`.)
        .env("CDO_SPEED_TEST_WALL_IS_CPU", "1")
        // TLS-171 (Fable r1): the stub perf's `ack` is a Python start; at load
        // 50-150 the default 5 s attach limit could leave a call uncounted, so a
        // row lost its clock and its label. A wait limit, not a verdict tolerance;
        // a test that tests the limit passes its own value in `env`.
        .env("CDO_SPEED_INSTR_ATTACH_S", "60")
        // TLS-172: the other wait limits, raised so a stall of a trivial step
        // (a stub server's exit, the IR report child's `end`, the probe, perf's
        // stop, the reaper) cannot fail a test. Wait limits, not verdicts. A
        // call's own limit keeps its 900 s default (CDO_SPEED_CALL_TIMEOUT_S).
        .env("CDO_SPEED_PROBE_TIMEOUT_S", "600")
        .env("CDO_SPEED_SERVER_EXIT_S", "600")
        .env("CDO_SPEED_CLOSE_WAIT_S", "600")
        .env("CDO_SPEED_INSTR_STOP_S", "600")
        .env("STUB_REAPER_WAIT_S", "600")
        .env("CDO_HOST_SUSPENDED_FILE", dir.join("suspended-default"))
        // TLS-190: never the host's real suspend log (a real suspend would void
        // the run); none at this path, so the clock decides unless a test gives one.
        .env("CDO_SLEEP_LOG", dir.join("sleep-default.jsonl"));
    // An empty value removes the variable (a test turning a default off).
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    // After `env`, which may set another PATH.
    let out = crate::on_host(&mut cmd, machine)
        .output()
        .expect("spawn python3 scripts/cdo-speed");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // TLS-126 sol r1: every orphan of the run (the stub's IR report children)
    // was reaped; none is left a zombie.
    assert!(text.contains(" orphan(s), 0 left"), "{text}");
    // TLS-266: no stub perf outlived cdo-speed or its servers (it ends itself
    // then, so the reaper's count no longer shows a perf cdo-speed left).
    let orphaned = std::fs::read_to_string(state.join("perf-orphaned")).unwrap_or_default();
    assert!(
        orphaned.is_empty(),
        "a stub perf was left running: {orphaned}\n{text}"
    );
    (out.status.code(), text)
}

/// ⟨TLS-83⟩ cdo-speed counts each call's user-mode instructions (a stub perf,
/// SPEED_PERF_STUB, reading what the stub servers publish) and reports the
/// instruction ratio per call, and on its verdict line for the model build and
/// the round total. The limit (x1.02) is ADVISORY: a head doing 5 % more work
/// is reported ("ADVISORY (not failing)") and still PASSes. When perf cannot
/// count, the run says so and judges CPU and wall only, as before.
///
/// Mutations (2026-11-18): the advisory appended to `failed` instead -> the 5 %
/// head FAILs (red); the instruction summary dropped from the verdict line ->
/// no `instructions: build x1.0500` there (red); `instr_probe` treating a perf
/// that cannot run as counting -> the run without perf breaks instead of
/// falling back (red). Each restored, green. Review r1 (Fable): the OSError
/// guard in `instr_start` narrowed away -> the vanished perf breaks the run
/// (red); `instr_stop` returning a 0 count -> `round-total x0.8333` with one
/// uncounted call (red; the all-calls-uncounted case alone stayed GREEN under
/// this break, both sides' totals being 0, hence the one-call case). Each
/// restored, green. TLS-92's gate (2026-11-18): the wait for perf's `ack` skipped
/// -> "no call fully counted" under a stand-in perf whose counters come up 0.5 s
/// after `enable` (red; with the delay BEFORE the FIFO open instead, the break
/// stayed GREEN: the open itself synchronized, so the stub now lags where real
/// perf does). Restored, green. TLS-111 (2026-11-21): the verdict saying "no
/// call fully counted" whatever the count -> "...; 37 of 40 calls counted)"
/// beside it (red); restored, green. Review r2 (sol): the STUB_PERF_EARLY case is
/// deterministic (each stub server answers once its perf has ended) and checks
/// every record; `instr_stop` reading an early-ended perf's output anyway ->
/// "a perf that ended early was counted" (red); restored, green. TLS-286
/// (2026-12-10): a perf whose end is under way at the stop (poll() alive, it
/// exits 0) is not counted; the exit-status rule dropped (any reaped perf
/// counted) -> "a perf that ended early was counted", 32 of 40 calls counted
/// (red; speed_prints_each_uncounted_calls_refusal red too); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_reports_instructions_and_their_limit_is_advisory() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let perf = bin.path().join("perf");
    std::fs::write(&perf, SPEED_PERF_STUB).unwrap();
    std::fs::set_permissions(&perf, std::fs::Permissions::from_mode(0o755)).unwrap();
    let perf = perf.to_str().unwrap();
    let verdict = |text: &str| -> String {
        text.lines()
            .rfind(|l| l.contains("cdo-speed: PASS") || l.contains("cdo-speed: FAIL"))
            .unwrap_or_else(|| panic!("a verdict line: {text}"))
            .to_string()
    };

    // Head does 5 % more work: reported, advisory, still a PASS.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_INSTR_HEAD", "1.05"),
        ],
    );
    assert_eq!(code, Some(0), "an advisory must not fail the run: {text}");
    let v = verdict(&text);
    assert!(
        v.contains("cdo-speed: PASS")
            && v.contains(
                "instructions: build x1.0500, round-total x1.0500; limit x1.02 judges CLOCK rows, advisory on other rows, ADVISORY: "
            ),
        "{text}"
    );
    assert!(
        text.contains("ADVISORY (not failing): build: instructions x1.0500"),
        "{text}"
    );

    // The same work: x1.0000, no advisory. The stand-in perf starts 0.5 s late
    // (longer than the old fixed 0.2 s attach wait, which then counted the call
    // from part-way, a 0: TLS-92's gate): every call is still counted whole,
    // round total included, since the call waits for perf's `ack`.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_PERF_SLOW", "0.5"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        verdict(&text)
            .contains("(instructions: build x1.0000, round-total x1.0000; limit x1.02 judges CLOCK rows, advisory on other rows)"),
        "{text}"
    );
    assert!(!text.contains("ADVISORY"), "{text}");

    // No perf: said, and CPU and wall only.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", "/nonexistent/perf"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("instructions: NOT counted, CPU and wall only"),
        "{text}"
    );
    assert!(
        verdict(&text).contains("(instructions: not counted, CPU and wall only)"),
        "{text}"
    );

    // Review r1 (Fable): perf gone after the probe (starting it for a call
    // fails): the calls are not counted, and the run still passes.
    let gone = tempfile::tempdir().unwrap();
    let gone_perf = gone.path().join("perf");
    std::fs::write(&gone_perf, SPEED_PERF_STUB).unwrap();
    std::fs::set_permissions(&gone_perf, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", gone_perf.to_str().unwrap()),
            ("STUB_PERF_VANISH", "1"),
        ],
    );
    assert_eq!(code, Some(0), "counting broke the run: {text}");
    assert!(
        verdict(&text).contains("(instructions: no call fully counted; limit x1.02 judges CLOCK rows, advisory on other rows)"),
        "{text}"
    );

    // Review r1 (Fable): calls with no instruction counted on either core type
    // are not counted (a 0 pulled the round total down).
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_PERF_NONE", "1"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        verdict(&text).contains("(instructions: no call fully counted; limit x1.02 judges CLOCK rows, advisory on other rows)"),
        "{text}"
    );

    // ... and ONE such call among counted ones (head's 9th call on the rounds'
    // server, a round call) leaves that call and the round total uncounted, not
    // a total pulled down by a 0.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_INSTR_ZERO_CALL", "9"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let v = verdict(&text);
    assert!(
        v.contains(
            "(instructions: build x1.0000; limit x1.02 judges CLOCK rows, advisory on other rows; "
        ) && v.contains(" calls counted)")
            && !v.contains(" 0 of "),
        "the round total took a 0, or the count of counted calls is missing: {text}"
    );

    // TLS-111 (an A/A run counted 55 of 64 calls and said "no call fully
    // counted"): with head's builds and a round call uncounted, neither summary
    // ratio exists, and the verdict says how many calls were counted.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_INSTR_ZERO_CALL", "1,9"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let v = verdict(&text);
    assert!(
        v.contains(
            "(instructions: build and round-total not fully counted; limit x1.02 judges CLOCK rows, advisory on other rows; "
        ) && v.contains(" calls counted)")
            && !v.contains("no call fully counted"),
        "{text}"
    );

    // Review r1 (sol): a perf that never acks costs each server at most
    // INSTR_GIVE_UP waits, then its calls go uncounted, said once.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_PERF_NOACK", "1"),
            ("CDO_SPEED_INSTR_ATTACH_S", "0.3"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let gave_up = text
        .matches("perf failed to attach 3 times in a row")
        .count();
    assert!(gave_up > 0, "no give-up: {text}");
    // No server tried more than 3 times (a server with fewer calls tries fewer
    // times), and those that gave up tried exactly 3. Counted from cdo-speed's
    // own line per failed attach, by server pid (TLS-103: the stub perf's log
    // missed an attempt whose stub was still starting when the 0.3 s ran out,
    // under load). The stub's log still bounds the attaches it saw. Break: the
    // give-up's early return dropped -> a server tries on every call (red; the
    // message alone stayed GREEN under that break, since it is printed at the
    // third failure either way).
    let mut per_server = std::collections::BTreeMap::<String, usize>::new();
    for l in text.lines().filter(|l| l.contains("perf attach failed (")) {
        let pid = l.split("(pid ").nth(1).unwrap().split(')').next().unwrap();
        *per_server.entry(pid.to_string()).or_default() += 1;
    }
    assert!(
        per_server.values().all(|&n| n <= 3),
        "attaches went on after the give-up: {per_server:?}"
    );
    assert_eq!(
        per_server.values().filter(|&&n| n == 3).count(),
        gave_up,
        "{per_server:?}"
    );
    let mut stub_saw = std::collections::BTreeMap::<String, usize>::new();
    for pid in std::fs::read_to_string(dir.path().join("state-/perf-attaches"))
        .unwrap_or_default()
        .lines()
    {
        *stub_saw.entry(pid.to_string()).or_default() += 1;
    }
    assert!(
        stub_saw.values().all(|&n| n <= 3),
        "the stub saw attaches after the give-up: {stub_saw:?}"
    );
    assert!(
        verdict(&text).contains("(instructions: no call fully counted; limit x1.02 judges CLOCK rows, advisory on other rows)"),
        "{text}"
    );

    // Review r2 (sol): a perf that acks but never stops ends its server's
    // counting at the first stop timeout. Break: no give-up on a stop timeout
    // (each ack resets the attach streak: every call tries again).
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_PERF_NOSTOP", "1"),
            ("CDO_SPEED_INSTR_STOP_S", "0.3"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("perf did not stop within 0.3 s"), "{text}");
    let mut per_server = std::collections::BTreeMap::<String, usize>::new();
    for pid in std::fs::read_to_string(dir.path().join("state-/perf-attaches"))
        .unwrap()
        .lines()
    {
        *per_server.entry(pid.to_string()).or_default() += 1;
    }
    assert!(
        per_server.values().all(|&n| n == 1),
        "a server kept counting after perf hung at its stop: {per_server:?}"
    );

    // Review r2 (sol): a perf that ended before cdo-speed stopped it (valid
    // output, part of the call) gives no count. Break: its output read anyway
    // (every call counted, x1.0000).
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf),
            ("STUB_PERF_EARLY", "1"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    // TLS-111 review r2 (sol): deterministic now (each stub server answers only
    // once its perf has ended its counting; TLS-286: its exit still under way,
    // as under load), and checked per call: no record holds a count,
    // not only no summary ratio (a count can make a CPU failure advisory).
    assert!(
        verdict(&text).contains("(instructions: no call fully counted; limit x1.02 judges CLOCK rows, advisory on other rows)"),
        "a perf that ended early was counted: {text}"
    );
    let json = speed_json(dir.path());
    let counted: Vec<_> = json["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| !r["instr"].is_null() || !r["counts"].is_null())
        .map(|r| format!("{} {} r{}", r["call"], r["side"], r["round"]))
        .collect();
    assert!(
        counted.is_empty(),
        "early-ended calls with a count: {counted:?}"
    );
}

/// Review r2 (sol): the preflight is cdo-speed's own probe (`instr_probe`), so
/// it counts through the same pinned groups (`perf_event_args`) the attaches
/// use. `perf`: the perf command to probe (CDO_SPEED_PERF), None for the real
/// one. Err with the reason when it cannot count (review r4, sol: the reply is
/// matched exactly; "cannot: ..." once read as "can").
#[cfg(target_os = "linux")]
fn speed_real_perf_probe(perf: Option<&std::path::Path>) -> Result<(), String> {
    let probe = r#"
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cdo_speed", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("cdo_speed", loader))
loader.exec_module(m)
events, why = m.instr_probe()
print("can" if events else f"cannot: {why}")
"#;
    let mut cmd = crate::clean_env::command("python3");
    cmd.args(["-c", probe])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .env("ALSEM_SPEED_CACHE", "/nonexistent/cdo-speed-cache");
    if let Some(perf) = perf {
        cmd.env("CDO_SPEED_PERF", perf);
    }
    let out = cmd.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && said == "can" {
        Ok(())
    } else {
        Err(format!(
            "{said}{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// ⟨TLS-130 review r4, sol⟩ The real-perf preflight says no where perf cannot
/// count: a perf that fails every run (exit 1, no output) gives Err with
/// cdo-speed's reason, so `speed_counts_instructions_with_the_real_perf` skips
/// instead of asserting counts.
///
/// Mutation (2026-11-26): the reply matched by prefix again
/// (`said.starts_with("can")`) -> "a perf that cannot count passed the
/// preflight" (red). Restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_real_perf_probe_says_when_perf_cannot_count() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let perf = bin.path().join("perf");
    std::fs::write(&perf, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&perf, std::fs::Permissions::from_mode(0o755)).unwrap();
    let got = speed_real_perf_probe(Some(&perf));
    assert!(
        got.as_ref().is_err_and(|why| why.starts_with("cannot: ")),
        "a perf that cannot count passed the preflight: {got:?}"
    );
}

/// ⟨TLS-83⟩ The REAL perf counts the stub servers' calls: one binary twice, so
/// every ratio is about 1 and no line says "not counted". This pins perf's
/// actual output format (event names, `-x,` columns, `<not counted>`), which the
/// stub perf only imitates. Skipped, saying so, where perf cannot count
/// user-mode instructions (CI, a host whose perf sysctls reset;
/// `speed_real_perf_probe`), and (review r4, sol) where every call's attach was
/// refused for a stated reason: that is no regression, so the test skips with
/// the reasons rather than failing. TLS-143 (Fable TLS-130 r5): only a timeout
/// (no FIFO or ack in time, no stop in time) skips; a perf that ended early
/// fails the test. Proof (2026-11-30): `instr_stop` stopping perf before its
/// early check (every call "perf ended before the call did") -> "no call
/// counted under the real perf" (red); the same break with that reason back in
/// `ATTACH_SIDE` -> skipped (green), so the list decides. Both restored, green.
/// TLS-172 (2026-11-30): `instr_stop` fed a pinned rival's rows on every call
/// (cpu_core `<not counted>` at 0 ns and 100.00 %) -> "skipped: another pinned
/// perf user holds the counters" (green); the same with that skip off -> "no
/// call counted under the real perf" (red), so the skip decides. Both restored.
#[cfg(target_os = "linux")]
#[test]
fn speed_counts_instructions_with_the_real_perf() {
    if let Err(why) = speed_real_perf_probe(None) {
        eprintln!("skipped: perf cannot count through cdo-speed's pinned groups here: {why}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // TLS-143: a fixed amount of work per declared second (STUB_BURN_ITERS).
    // Whole counts now judge a CLOCK row on its instructions, and a timed burn's
    // real count follows the host's clock (x1.11 beside CLOCK x1.157 in a run).
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[("CDO_SPEED_INSTR", "1"), ("STUB_BURN_ITERS", "20000000")],
    );
    assert_eq!(code, Some(0), "{text}");
    let v = text
        .lines()
        .rfind(|l| l.contains("cdo-speed: PASS"))
        .unwrap_or_else(|| panic!("{text}"))
        .to_string();
    assert!(text.contains("instructions: counted per call"), "{text}");
    let json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("state-/out/speed.json")).unwrap(),
    )
    .unwrap();
    // TLS-130 removed the systematic refusal (a PMU's events enabled and read
    // apart while a server thread ran; pinned by
    // `speed_perf_groups_keep_a_pmus_running_times_equal`). Refusals outside the
    // run's control stay legitimate under the suite's load, any number of them
    // (review r1, sol): an attach whose ack takes over CDO_SPEED_INSTR_ATTACH_S
    // (5 s; 60 s in `speed_with_stub` since TLS-171), a short call whose /proc CPU
    // ticks missed `covers`' band (before TLS-171's declared readings), a pinned
    // group that lost its counters. Each uncounted TIMED record must carry its
    // own reason (`uncounted`), so a refusal printed by an untimed rebuild
    // (`head2-again` in the TLS-130 log) cannot stand in for it. The verdict
    // with ratios missing is pinned deterministically by
    // `speed_prints_each_uncounted_calls_refusal`.
    // TLS-172: some calls read "not covered" here, and cannot be made always
    // covered. Under the stub clock a call's CPU is the seconds the stub declares,
    // while the real perf's running time is the real CPU of its fixed burn
    // (STUB_BURN_ITERS, TLS-143), whose length differs between a P-core and an
    // E-core by more than `covers`' 2 % band. Declaring the measured CPU instead
    // would let host load move CPU verdicts again (TLS-171), and judging coverage
    // on /proc's real CPU would break the stub-perf tests that set coverage. The
    // short calls stay within COVER_ABS and are counted; this test needs one.
    let records = json["records"].as_array().unwrap();
    let calls: Vec<_> = records.iter().filter(|r| r["total"] != true).collect();
    let uncounted: Vec<_> = calls
        .iter()
        .filter(|r| r["instr"].is_null() || r["cycles"].is_null())
        .collect();
    let silent: Vec<_> = uncounted
        .iter()
        .filter(|r| !r["uncounted"].is_string())
        .map(|r| {
            format!(
                "{} {} r{}.{}",
                r["call"], r["side"], r["round"], r["warm_pass"]
            )
        })
        .collect();
    assert!(
        silent.is_empty(),
        "an uncounted call without its reason: {silent:?}\n{text}"
    );
    // Review r2 (Fable): the count in the log, so a drift towards refusing most
    // calls is visible; review r3: at least one counted call (a second buys
    // nothing, and more refusals under load are no regression).
    eprintln!(
        "real perf: {} of {} calls counted",
        calls.len() - uncounted.len(),
        calls.len()
    );
    // Review r4 (sol): no call counted only because no attach got through (a
    // slow perf under load, three times on each server) is no regression:
    // skipped with the reasons. A refused OUTPUT on every call (a perf format
    // change, or a pinned rival holding the counters) still fails below.
    // TLS-143 (Fable TLS-130 r5): only the timeout causes skip. A perf that
    // ended early (before its control FIFO, its ack or the call) or an attach
    // refused by the OS is a failure: "this server's perf gave up" follows
    // only failed attaches or a stop timeout, each with its own record here.
    const ATTACH_SIDE: [&str; 4] = [
        "perf attach failed: perf did not open its control FIFO in time",
        "perf attach failed: perf gave no ack",
        "this server's perf gave up",
        "perf did not stop",
    ];
    if uncounted.len() == calls.len()
        && uncounted.iter().all(|r| {
            r["uncounted"]
                .as_str()
                .is_some_and(|why| ATTACH_SIDE.iter().any(|a| why.starts_with(a)))
        })
    {
        eprintln!(
            "skipped: no attach got through under the real perf: {:?}",
            uncounted
                .iter()
                .map(|r| &r["uncounted"])
                .collect::<Vec<_>>()
        );
        return;
    }
    // TLS-172: another pinned perf user on this host holding the counters (a
    // CPU-wide pinned group, or the NMI watchdog's) refuses every call the same
    // way: its perf output not taken as a count, with a PMU `<not counted>` at
    // 0 ns and 100.00 % (TLS-143's probe: a pinned group that never got its
    // counters). That is the host, not a regression: skipped, saying so. Any
    // other refused output on every call still fails below.
    let refusals: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("perf output not taken as a count: "))
        .collect();
    if uncounted.len() == calls.len()
        && uncounted
            .iter()
            .all(|r| r["uncounted"] == "perf output not taken as a count")
        && !refusals.is_empty()
        && refusals
            .iter()
            .all(|l| l.contains("<not counted>,,") && l.contains(",0,100.00,,"))
    {
        eprintln!(
            "skipped: another pinned perf user holds the counters (`pgrep -a -x perf`): {}",
            refusals[0]
        );
        return;
    }
    assert!(
        uncounted.len() < calls.len(),
        "no call counted under the real perf (reasons: {:?}); a real perf format \
         change refuses every call, as does another pinned perf user holding the counters \
         (`pgrep -a -x perf`)\n{text}",
        uncounted
            .iter()
            .map(|r| &r["uncounted"])
            .collect::<Vec<_>>()
    );
    // TLS-183 (Fable TLS-143 after-review): the real perf's `-v` enabled times reach
    // `partial_count`. A stub call is one Python thread, so a whole count's running time
    // summed over the PMUs equals its enabled time: a share of 100 % (Fable read exactly
    // that on real single-thread calls). Every counted call must carry both shares (perf
    // -v read, not "no enabled time"), and one must read 100 %. Not bitwise 100: the PMUs'
    // enabled clocks can stop up to ~9 us apart (TLS-143 probe), so a 0.1-point band; a
    // missing `-v` reads `null`, far outside it. Only one call must read 100 %, as a pinned
    // rival under the suite's load can take the counters part-way through a call (TLS-172).
    // That call's `partial` is null, or exactly `partial_count`'s "<pmu> not counted" for
    // one PMU (review r1, Fable and sol): a call that stayed on one core type leaves the
    // other PMU at 0 ns, which `partial_count` takes as partial while its shares read 100;
    // whether a call does is the scheduler's choice. Any other `partial` is rejected.
    let counted_calls: Vec<_> = calls.iter().filter(|r| !r["instr"].is_null()).collect();
    let unread: Vec<String> = counted_calls
        .iter()
        .filter(|r| {
            r["partial"]
                .as_str()
                .is_some_and(|p| p.contains("no enabled time"))
                || ["instructions", "cycles"]
                    .iter()
                    .any(|k| !r["running_pct"][k].is_number())
        })
        .map(|r| {
            format!(
                "{} {} r{}: partial {} running_pct {}",
                r["call"], r["side"], r["round"], r["partial"], r["running_pct"]
            )
        })
        .collect();
    assert!(
        unread.is_empty(),
        "the real perf's enabled times (perf -v, in the -o file) were not read: {unread:?}\n{text}"
    );
    let whole_at_100 = |r: &&&serde_json::Value| {
        let partial_ok = match r["partial"].as_str() {
            None => r["partial"].is_null(),
            Some(p) => p == "cpu_core not counted" || p == "cpu_atom not counted",
        };
        partial_ok
            && ["instructions", "cycles"].iter().all(|k| {
                r["running_pct"][k]
                    .as_f64()
                    .is_some_and(|p| (p - 100.0).abs() < 0.1)
            })
    };
    assert!(
        counted_calls.iter().any(whole_at_100),
        "no counted single-thread call read a running share of 100 % (partial null or one PMU \
         not counted): {:?}\n{text}",
        counted_calls
            .iter()
            .map(|r| (&r["call"], &r["partial"], &r["running_pct"]))
            .collect::<Vec<_>>()
    );
    if uncounted.is_empty() {
        assert!(
            v.contains("(instructions: build x") && v.contains("round-total x"),
            "{text}"
        );
    } else {
        let counted = records
            .iter()
            .filter(|r| r["instr"].as_f64().is_some_and(|i| i > 0.0))
            .count();
        assert!(
            v.contains(&format!("; {counted} of {} calls counted)", records.len())),
            "{text}"
        );
    }
    // TLS-111: user cycles too, under the real perf's running-% columns (the
    // unpinned stub servers move between core types, so a PMU's share alone is
    // below 100 while the kind's sum is 100).
    // The longest counted call (a short one can have 0 user seconds: no clock).
    let counted = calls
        .iter()
        .filter(|r| !r["instr"].is_null())
        .max_by(|a, b| a["cpu"].as_f64().partial_cmp(&b["cpu"].as_f64()).unwrap())
        .unwrap_or_else(|| panic!("a counted record: {json}"));
    // A clock only where the call had user seconds (review r2, sol).
    assert!(
        counted["cycles"].as_f64().is_some_and(|c| c > 0.0)
            && (counted["user"].as_f64().is_none_or(|u| u <= 0.0)
                || counted["clock"].as_f64().is_some_and(|c| c > 0.0)),
        "the real perf's cycles were not counted: {counted}"
    );
}

/// ⟨TLS-130⟩ The REAL perf, started and stopped while the attached tasks run
/// (12 spinning processes, as a server's threads can be at a call's start or
/// end under load), with cdo-speed's own events (`perf_event_args`), twice:
/// every stop's output is taken as a count. A PMU's events apart are enabled
/// and read one after the other, so one of them ran longer: on server1 (perf
/// 7.0.14, 2026-11-25, no other perf user;
/// /work/.al-sem/tools-notes/tls130/probe-2026-11-25.log) 10 of 10 such stops
/// were refused ("multiplexed"), 0 of 10 grouped, so two stops pin it. Then
/// (review r1, hybrid only) a third stop with the spinners on the P-cores and
/// 16 ordinary cpu_core events beside ours: the pinned (`:D`) group must read
/// 100.00 % running (unpinned it read 49-50 %, probe-pinned-2026-11-25.log).
/// Skipped, saying so, where perf cannot count. Review r1 (sol): the third
/// stop uses only the P-cores in this process's CPU mask
/// (`os.sched_getaffinity`; none: that stop is skipped, saying so), every
/// spinner must be alive and inside that mask before perf attaches, and every
/// exit path reaps perf, the spinners and the pipes. Review r2 (Fable): the
/// test waits (up to 10 s) until each spinner's mask EQUALS the wanted one
/// (before `taskset` applies it, a spinner still has this process's mask);
/// spinners are registered one by one as each starts, and each ends by itself
/// after 120 s; perf ending before its ack prints its stderr; a refusal with a
/// `<not counted>` row at 100.00 % names the pinned-rival cause.
///
/// Mutation (2026-11-25, review r1): the P-core list back to the machine-wide
/// `cpu_core/cpus`, the test run under `taskset -c 12-21` (the E-cores, as a
/// cpuset without P-cores) -> "a spinner ended or runs outside this process's
/// CPUs" (red); restored, the same run -> "pinned stop skipped: no P-core",
/// green. Redone after review r2's wait for the wanted mask (2026-11-26): ->
/// "a spinner ended, or runs outside this process's CPUs [12, ..., 21] or the
/// wanted [0, ..., 11]" (red); restored, the same run green (below).
///
/// Mutation (2026-11-25): `perf_event_args` back to one `-e` per event ->
/// "stop 1 refused" with `cpu_core/instructions/u` at 2968286980 ns against its
/// cycles at 2968141108, `cpu_atom` 2729111466 against 2729080424 (red; also
/// "not one perf group per PMU" in `speed_perf_parsing_and_warm_judging`).
/// Restored, green. Redone at two stops (review r1): "stop 1 refused",
/// `cpu_core` instructions 2434296526 ns against cycles 2434751329 (the second
/// event longer this time; red). Restored, green. Review r1: `:D` dropped ->
/// "the pinned group was time-sliced" (now "did not run 100.00 %"), cpu_core
/// at 33.00 % (red). Restored,
/// green.
#[cfg(target_os = "linux")]
#[test]
fn speed_perf_groups_keep_a_pmus_running_times_equal() {
    let py = r#"
import importlib.machinery, importlib.util, os, select, signal, subprocess, sys, time
loader = importlib.machinery.SourceFileLoader("cdo_speed", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("cdo_speed", loader))
loader.exec_module(m)
events, why = m.instr_probe()
if not events:
    print(f"skipped: {why}")
    sys.exit(0)
# The CPUs this process may run on (review r1, sol: a container's cpuset can
# leave out the P-cores, where `taskset` to them fails).
allowed = os.sched_getaffinity(0)
RIVAL = ("another CPU-wide pinned perf user on the host may hold the counters (a real "
         "signal, not a flake: cdo-speed refuses such counts too). Check with "
         "`pgrep -a -x perf` and `pgrep -a -x samply` (look for `perf stat -a`/`record -a` "
         "or `:D` events), and the NMI watchdog: /proc/sys/kernel/nmi_watchdog")
# Each spinner ends by itself after 120 s, even if this script is killed.
# TLS-172: kept at 120 s: it bounds how long 12 orphan spinners would burn CPU
# beside other work if this script were killed; a stop takes about 1 s. The
# waits below are 600 s or unbounded: wait limits, not judgments.
SPIN = "import time\nend = time.monotonic() + 120\nwhile time.monotonic() < end: pass"
def stop_once(mask=None, extra=()):
    spin, perf, fds = [], None, []
    wanted = mask or allowed
    pre = ("taskset", "-c", ",".join(map(str, sorted(mask)))) if mask else ()
    # Every exit path reaps perf, the spinners and the pipes, each registered as
    # soon as it exists (reviews r1 and r2).
    try:
        for _ in range(12):
            spin.append(subprocess.Popen([*pre, sys.executable, "-c", SPIN]))
        # Review r2 (Fable): wait until `taskset` has applied each mask; before,
        # a spinner still has this process's mask. TLS-172: bounded only by the
        # test harness (a spinner that ends stops the wait).
        while any(p.poll() is None and os.sched_getaffinity(p.pid) != wanted for p in spin):
            time.sleep(0.02)
        for p in spin:
            if (p.poll() is not None or os.sched_getaffinity(p.pid) != wanted
                    or not os.sched_getaffinity(p.pid) <= allowed):
                sys.exit(f"a spinner ended, or runs outside this process's CPUs "
                         f"{sorted(allowed)} or the wanted {sorted(wanted)}")
        # Counting from `enable`'s ack, as cdo-speed does: no stop before perf runs.
        ctl_r, ctl_w = os.pipe()
        fds.append(ctl_r)
        fds.append(ctl_w)
        ack_r, ack_w = os.pipe()
        fds.append(ack_r)
        fds.append(ack_w)
        perf = subprocess.Popen([m.PERF, "stat", "--no-scale", "-x,", *extra,
                                 *m.perf_event_args(events),
                                 "-D", "-1", "--control", f"fd:{ctl_r},{ack_w}",
                                 "-p", ",".join(str(p.pid) for p in spin)],
                                pass_fds=(ctl_r, ack_w), stderr=subprocess.PIPE, text=True)
        os.write(ctl_w, b"enable\n")
        deadline = time.monotonic() + 600
        got = b""
        while b"ack" not in got:
            if perf.poll() is not None:
                sys.exit(f"perf ended before its ack (exit {perf.returncode}): "
                         f"{perf.stderr.read()}")
            left = deadline - time.monotonic()
            if left <= 0:
                sys.exit("perf gave no ack in 600 s")
            if select.select([ack_r], [], [], min(left, 0.5))[0]:
                got += os.read(ack_r, 64)
        time.sleep(0.5)
        perf.send_signal(signal.SIGINT)
        text = perf.communicate(timeout=600)[1]
    finally:
        if perf is not None and perf.poll() is None:
            perf.kill()
            perf.wait()
        for p in spin:
            p.kill()
            p.wait()
        for fd in fds:
            os.close(fd)
    if m.perf_parse(text, events) is None:
        # A pinned group that got no counters reads `<not counted>` at 100.00 %.
        # Both on one event's row (review r3, sol).
        lost = any(ln.startswith("<not counted>,") and ln.split(",")[4:5] == ["100.00"]
                   for ln in text.splitlines())
        sys.exit(f"refused{': ' + RIVAL if lost else ''}:\n{text}")
    return text
def cpu_list(text):
    out = set()
    for part in text.strip().split(","):
        lo, _, hi = part.partition("-")
        out.update(range(int(lo), int(hi or lo) + 1))
    return out
for stop in range(2):
    stop_once()
# Pinned (review r1): spinners on the P-cores beside 16 ordinary cpu_core
# events (two groups of 8; 8 general counters): unpinned, our group would run
# about half the time; pinned, all of it. Only on the P-cores this process may
# use; none: that stop is skipped, saying so.
p_cores = set()
if events == m.HYBRID_EVENTS:
    p_cores = cpu_list(open("/sys/bus/event_source/devices/cpu_core/cpus").read()) & allowed
    if not p_cores:
        print(f"pinned stop skipped: no P-core in this process's CPUs {sorted(allowed)}")
if p_cores:
    eight = ("cpu_core/branches/u,cpu_core/branch-misses/u,cpu_core/cache-misses/u,"
             "cpu_core/cache-references/u,cpu_core/L1-dcache-loads/u,cpu_core/LLC-loads/u,"
             "cpu_core/LLC-load-misses/u,cpu_core/dTLB-loads/u")
    text = stop_once(p_cores, ("-e", "{" + eight + "}", "-e", "{" + eight + "}"))
    ours = [ln for ln in text.splitlines() if ",cpu_core/instructions/u," in ln
            or ",cpu_core/cycles/u," in ln]
    if len(ours) != 2 or any(ln.split(",")[4] != "100.00" for ln in ours):
        # Every spinner was on the P-cores (checked), so a share under 100 % is a
        # time-sliced group: `:D` is missing.
        sys.exit(f"the pinned group did not run 100.00 %: `:D` is missing.\n{text}")
print("ok")
"#;
    let out = crate::clean_env::command("python3")
        .args(["-c", py])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .env("ALSEM_SPEED_CACHE", "/nonexistent/cdo-speed-cache")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success() && (text.contains("ok") || text.contains("skipped: ")),
        "{text}"
    );
    eprintln!("{text}");
}

/// cdo-speed's lines that say why a call went uncounted (one per call; an
/// attach give-up then stops printing, after 3 failed attaches).
#[cfg(target_os = "linux")]
fn speed_refusals(text: &str) -> Vec<&str> {
    const WHY: [&str; 5] = [
        "perf output not taken as a count",
        "call not counted",
        "perf attach failed",
        "NOT COVERED",
        "perf did not stop",
    ];
    text.lines()
        .filter(|l| WHY.iter().any(|w| l.contains(w)))
        .collect()
}

/// ⟨TLS-130⟩ An uncounted call prints why, and the verdict says how many
/// calls were counted: the stub perf multiplexes only the run's first attach
/// (STUB_PERF_MUX_ATTACH 1: cpu_core's cycles ran 10 % shorter). Exactly one
/// call record has no count, exactly one refusal line is printed, naming that
/// call's side's server with perf's rows, and the verdict's "N of M calls
/// counted" matches speed.json. The other silent paths (perf ending early, an
/// unreadable output, no instruction at all) print a refusal too; perf ending
/// early is checked here as well (STUB_PERF_EARLY: every call), and so is a
/// perf a foreign SIGINT ended mid-call (STUB_PERF_FOREIGN_INT, TLS-286).
///
/// TLS-286 proof (2026-12-10): `not sent or` dropped from `instr_stop` (a perf
/// dead at the stop with exit -2 counted) -> "a perf a foreign SIGINT ended
/// mid-call was counted" (red); restored, green.
///
/// Mutations (2026-11-25): the "perf output not taken as a count" print
/// dropped -> "one refusal line for the one uncounted call" (red); the
/// early-end print dropped -> "an early-ended call without its refusal" (red).
/// Each restored, green. A pinned group without counters (STUB_PERF_PINNED_LOST,
/// split 70/30) is refused as perf output on every call. Review r1: the
/// `<not counted>`-at-0.00-% rule dropped from `perf_parse` -> "a pinned group
/// without counters was counted: 0 of 40 refused" (red). Restored, green.
/// Review r1 (sol), 2026-11-26: the record's reason dropped in `timed_call`
/// (`refusal = None`) -> "the refusal's reason on its own record" (red).
/// Restored, green. Only `Server._instr_start`'s perf call changed to one `-e`
/// per event (`perf_event_args` and the probe left as they are) -> "every
/// attach with one pinned group per PMU: 46 attaches, wrong: [[..., "-e",
/// "cpu_core/instructions/u", "-e", "cpu_core/cycles/u", ...]]" (red).
/// Restored, green. TLS-143 (2026-11-30): `-v` dropped from that perf call ->
/// "a counted call without its summed running %" (red, every call partial
/// before the argv check is reached). Restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_prints_each_uncounted_calls_refusal() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![("CDO_SPEED_INSTR", "1"), ("CDO_SPEED_PERF", perf.as_str())];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };

    let (dir, code, text) = run(&[("STUB_PERF_MUX_ATTACH", "1")]);
    assert_eq!(code, Some(0), "{text}");
    let json = speed_json(dir.path());
    let records = json["records"].as_array().unwrap();
    let uncounted: Vec<_> = records
        .iter()
        .filter(|r| r["total"] != true && r["instr"].is_null())
        .collect();
    assert_eq!(uncounted.len(), 1, "one call muxed: {uncounted:?}\n{text}");
    let side = uncounted[0]["side"].as_str().unwrap();
    let refusals = speed_refusals(&text);
    assert!(
        refusals.len() == 1
            && refusals[0].contains(&format!("cdo-speed: {side}"))
            && refusals[0].contains("perf output not taken as a count")
            && refusals[0].contains(",cpu_core/cycles/u,"),
        "one refusal line for the one uncounted call ({side}): {refusals:?}\n{text}"
    );
    let counted = records
        .iter()
        .filter(|r| r["instr"].as_f64().is_some_and(|i| i > 0.0))
        .count();
    assert!(
        speed_verdict(&text).contains(&format!("; {counted} of {} calls counted)", records.len())),
        "the verdict's counted calls: {counted} of {}\n{text}",
        records.len()
    );
    // Review r1 (sol): the refusal is tied to its timed record, and the verdict
    // with a ratio missing is deterministic: the muxed call is the run's first
    // timed call (base's build, warm-up pass 1), so the build has no ratio and
    // the round total keeps its own.
    assert!(
        uncounted[0]["call"] == "build"
            && uncounted[0]["uncounted"] == "perf output not taken as a count"
            && records
                .iter()
                .filter(|r| r["total"] != true && !r["instr"].is_null())
                .all(|r| r["uncounted"].is_null()),
        "the refusal's reason on its own record: {uncounted:?}\n{text}"
    );
    // Review r4 (Fable): each counted call's running % summed per kind over the
    // PMUs (`running_pct`; the stub prints 100 + 0), so a real run shows how
    // often the under-100 rule withholds.
    let no_pct: Vec<_> = records
        .iter()
        .filter(|r| r["total"] != true && !r["instr"].is_null())
        .filter(|r| {
            !(r["running_pct"]["instructions"].as_f64() == Some(100.0)
                && r["running_pct"]["cycles"].as_f64() == Some(100.0))
        })
        .map(|r| format!("{} {} {}", r["call"], r["side"], r["running_pct"]))
        .collect();
    assert!(
        no_pct.is_empty(),
        "a counted call without its summed running %: {no_pct:?}"
    );
    let v = speed_verdict(&text);
    assert!(
        v.contains("(instructions: round-total x") && !v.contains("build x"),
        "the verdict with the build's ratio missing: {v}"
    );
    // Review r1 (sol): the arguments of every real attach (`-p`, from
    // `Server._instr_start`), spelled out, not taken from `perf_event_args`.
    let argv = std::fs::read_to_string(dir.path().join("state-/perf-argv")).unwrap();
    let attaches: Vec<Vec<String>> = argv
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let want = [
        "-e",
        "{cpu_core/instructions/u,cpu_core/cycles/u}:D",
        "-e",
        "{cpu_atom/instructions/u,cpu_atom/cycles/u}:D",
    ];
    let bad: Vec<_> = attaches
        .iter()
        .filter(|a| {
            let events: Vec<&str> = a
                .iter()
                .enumerate()
                .filter(|(i, x)| *x == "-e" || (*i > 0 && a[i - 1] == "-e"))
                .map(|(_, x)| x.as_str())
                .collect();
            // `-v` (TLS-143): without it no count has enabled times.
            events != want || !a.iter().any(|x| x == "-p") || !a.iter().any(|x| x == "-v")
        })
        .collect();
    assert!(
        // At least one attach per timed call (untimed rebuilds attach too).
        attaches.len() >= records.iter().filter(|r| r["total"] != true).count() && bad.is_empty(),
        "every attach with one pinned group per PMU: {} attaches, wrong: {bad:?}",
        attaches.len()
    );

    let (_dir, code, text) = run(&[("STUB_PERF_EARLY", "1")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.lines()
            .filter(|l| l.contains("perf ended before the call did; call not counted"))
            .count()
            >= 2,
        "an early-ended call without its refusal: {text}"
    );

    // TLS-286 (Fable): a perf that a FOREIGN SIGINT ended mid-call exits as our stop
    // would (-2), but was not alive at the stop: no call is counted.
    let (dir, code, text) = run(&[("STUB_PERF_FOREIGN_INT", "1")]);
    assert_eq!(code, Some(0), "{text}");
    let counted: Vec<_> = speed_json(dir.path())["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| !r["instr"].is_null() || !r["counts"].is_null())
        .map(|r| format!("{} {} r{}", r["call"], r["side"], r["round"]))
        .collect();
    assert!(
        counted.is_empty() && text.contains("call not counted (exit -2)"),
        "a perf a foreign SIGINT ended mid-call was counted: {counted:?}\n{text}"
    );

    // Review r1: cpu_core's pinned group got no counters (`<not counted>` at
    // 0 ns, 100.00 %) on calls that ran 70/30 over the PMUs: refused as perf
    // output, before coverage would see it.
    let (dir, code, text) = run(&[("STUB_PERF_PINNED_LOST", "1"), ("STUB_PERF_SPLIT", "0.3")]);
    assert_eq!(code, Some(0), "{text}");
    let records = speed_json(dir.path())["records"]
        .as_array()
        .unwrap()
        .clone();
    let calls = records.iter().filter(|r| r["total"] != true).count();
    let lost = text
        .lines()
        .filter(|l| {
            l.contains("perf output not taken as a count")
                && l.contains("<not counted>,,cpu_core/instructions/u,0,100.00,,")
        })
        .count();
    assert!(
        calls > 0
            && lost >= calls
            && records.iter().all(|r| r["instr"].is_null())
            && speed_verdict(&text).contains("(instructions: no call fully counted"),
        "a pinned group without counters was counted: {lost} of {calls} refused\n{text}"
    );
}

/// A stand-in perf (SPEED_PERF_STUB) in its own folder, executable.
#[cfg(target_os = "linux")]
pub(crate) fn stub_perf(dir: &std::path::Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let perf = dir.join("perf");
    std::fs::write(&perf, SPEED_PERF_STUB).unwrap();
    std::fs::set_permissions(&perf, std::fs::Permissions::from_mode(0o755)).unwrap();
    perf.to_str().unwrap().to_string()
}

/// ⟨TLS-266⟩ The stub perf ends within 30 s once its parent is killed (no
/// SIGINT comes then), in each place it waits: its last loop after the `ack`,
/// the STUB_PERF_NOACK loop, the open of a control FIFO nobody writes, and
/// under STUB_PERF_NOSTOP, which first must still ignore a SIGINT while its
/// parent lives. Each case waits for the stub's `perfpid.<pid>` file (it has
/// read its parent by then), never a fixed sleep. "dead at start": the parent
/// exits right after starting the stub, before the stub can read its parent;
/// the attached pid is the parent's own, as cdo-speed's servers end with it.
/// The driver is a subreaper (as speed_with_stub's reaper), so that stub reads
/// a live adopter as its parent: only its attached pid being gone ends it.
/// Each stub that ends says why in `perf-orphaned`. "zombie child":
/// `ZOMBIE_WAIT_CHILD` (speed_close_does_not_wait_on_a_zombie's fake engine
/// child) ends once the subreaper driver that should adopt it is killed while
/// its server still lives. A `finally` kills every process left, pass or
/// fail; the driver runs `owned`, so a killed test leaves none either.
///
/// Proofs (2026-12-08): the watcher thread not started -> all five stub cases
/// "still runs 5 s after its parent was killed" (red; the limit was 5 s then,
/// 30 s since review r2); the attached-pids check
/// dropped -> "dead at start" alone (red); NOSTOP's SIGINT not ignored -> "a
/// SIGINT ended the stub while its parent lived" (red); ZOMBIE_WAIT_CHILD's
/// loop back on the parent it was adopted by -> "zombie child" (red). Each
/// restored, green; "stubs left: 0" in every run. `perf-orphaned` (the
/// assert in speed_with_stub): `instr_start`'s `perf.kill()` deleted from
/// scripts/cdo-speed -> speed_reports_instructions_and_their_limit_is_advisory
/// red (its STUB_PERF_NOACK run); restored, green.
///
/// TLS-287 (2026-12-10): a stub mid-exec (empty cmdline) was taken for an ended
/// one; the driver's rule `alive` is asserted on hand-stated reads. `or not argv`
/// dropped -> "liveness rule: alive('R', '', '/p/perf') is False, expected True"
/// (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn stub_perf_ends_with_its_parent() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let py = r#"
import ctypes, os, signal, subprocess, sys, tempfile, time
perf, wait_child = sys.argv[1], sys.argv[2]
# A subreaper, as speed_with_stub's stub reaper: an orphaned stub comes here, so
# "dead at start" reads this live process as its parent (only its attached pid
# being gone can end it), and the stubs' zombies are this process's to reap.
if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
    sys.exit(f"prctl: errno {ctypes.get_errno()}")
# Starts the stub, `@SELF@` replaced by its own pid; waits on stdin, or exits at
# once with DEAD_AT_START.
PARENT = ("import os, subprocess, sys\n"
          "p = subprocess.Popen([x.replace('@SELF@', str(os.getpid())) for x in sys.argv[1:]])\n"
          "print(p.pid, flush=True)\n"
          "if os.environ.get('DEAD_AT_START'):\n    os._exit(0)\nsys.stdin.read()\n")
# A subreaper (as that test's driver) starting a server that forks the child.
ZDRIVER = ("import ctypes, os, subprocess, sys\nctypes.CDLL(None).prctl(36, 1, 0, 0, 0)\n"
           "code = sys.argv[1].replace('@DRIVER@', str(os.getpid()))\n"
           "p = subprocess.Popen([sys.executable, '-c', code], stdin=subprocess.PIPE)\n"
           "print(p.pid, flush=True)\nsys.stdin.read()\n")
def alive(state, argv, needle):
    # Alive and still ours (not a zombie, not a reused pid); state None: gone.
    # TLS-287: a live process in the middle of an exec (the stub's `env` starting
    # python3) reads an empty cmdline: it still runs ("dead at start" checks that
    # early; 6.5 % of reads during an exec chain were so). This never takes a real
    # end for a run: a zombie reads Z until reaped, a reaped pid is gone. A pid
    # reused by a process with an empty cmdline (a kernel thread) reads as running
    # and fails loudly ("still runs 30 s"), never passes.
    return state is not None and state not in ("Z", "X") and (needle in argv or not argv)
def running(pid, needle):
    try:
        state = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0]
        argv = open(f"/proc/{pid}/cmdline").read()
    except (OSError, IndexError):
        return alive(None, "", needle)
    return alive(state, argv, needle)
# TLS-287: the rule, hand-stated (`ends` and the cleanup read every stub through it).
for args, want in ((("R", "", "/p/perf"), True), (("R", "python3 /p/perf", "/p/perf"), True),
                   (("R", "python3 other", "/p/perf"), False), (("Z", "", "/p/perf"), False),
                   (("X", "python3 /p/perf", "/p/perf"), False), ((None, "", "/p/perf"), False)):
    if alive(*args) != want:
        sys.exit(f"liveness rule: alive{args} is {not want}, expected {want}")
procs, ours, failed = [], [], []
def stuck(*_):
    raise TimeoutError("the driver waited 300 s (a FIFO open or read, a file)")
signal.signal(signal.SIGALRM, stuck)
signal.alarm(300)
def wait_for(path):
    while not (os.path.exists(path) and open(path).read()):
        time.sleep(0.02)
def ends(name, pid, needle, what):
    end = time.monotonic() + 30  # a stub's Python start alone has passed 5 s under load
    while running(pid, needle) and time.monotonic() < end:
        time.sleep(0.05)
    if running(pid, needle):
        failed.append(f"{name}: {what}")
        return False
    return True
def case(name, env, ctl_writer, nostop=False):
    d = tempfile.mkdtemp()
    ctl, ack, out = (os.path.join(d, f) for f in ("ctl", "ack", "out"))
    os.mkfifo(ctl)
    os.mkfifo(ack)
    dead = "DEAD_AT_START" in env
    attached = "@SELF@" if dead else str(os.getpid())
    parent = subprocess.Popen(
        [sys.executable, "-c", PARENT, perf, "stat", "-x,", "-D", "-1", "--control",
         f"fifo:{ctl},{ack}", "-p", attached, "-o", out],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        env={**os.environ, "STUB_DIR": d, **env})
    procs.append(parent)
    stub = int(parent.stdout.readline())
    ours.append((stub, perf))
    if not dead:
        wait_for(os.path.join(d, f"perfpid.{os.getpid()}"))
        if ctl_writer:
            with open(ctl, "w") as c:
                c.write("enable\n")
            if not env.get("STUB_PERF_NOACK"):
                with open(ack) as k:
                    assert k.read() == "ack\n", name
        if nostop:
            os.kill(stub, signal.SIGINT)
            time.sleep(0.5)
            if not running(stub, perf):
                failed.append(f"{name}: a SIGINT ended the stub while its parent lived")
                return
        if not running(stub, perf):
            failed.append(f"{name}: the stub ended before its parent was killed")
            return
        parent.kill()
    parent.wait()
    if ends(name, stub, perf, "the stub still runs 30 s after its parent was killed") \
            and not os.path.exists(os.path.join(d, "perf-orphaned")):
        failed.append(f"{name}: the stub ended without saying so in perf-orphaned")
def zombie_child():
    d = tempfile.mkdtemp()
    pidf = os.path.join(d, "child")
    code = wait_child + f"    open({pidf!r}, 'w').write(str(os.getpid()))\n    after(3600)\nsys.stdin.read()"
    drv = subprocess.Popen([sys.executable, "-c", ZDRIVER, code], stdin=subprocess.PIPE,
                           stdout=subprocess.PIPE, text=True)
    procs.append(drv)
    ours.append((int(drv.stdout.readline()), "after(3600)"))  # the server
    wait_for(pidf)
    child = int(open(pidf).read())
    ours.append((child, "after(3600)"))
    drv.kill()
    drv.wait()
    ends("zombie child", child, "after(3600)",
         "the child still runs 30 s after the driver was killed (its server alive then)")
try:
    case("after the ack", {}, True)
    case("NOSTOP", {"STUB_PERF_NOSTOP": "1"}, True, nostop=True)
    case("NOACK", {"STUB_PERF_NOACK": "1"}, True)
    case("FIFO open", {}, False)
    case("dead at start", {"DEAD_AT_START": "1"}, False)
    zombie_child()
finally:
    for p in procs:
        if p.poll() is None:
            p.kill()
            p.wait()
    for pid, needle in ours:
        if running(pid, needle):
            os.kill(pid, signal.SIGKILL)
    signal.alarm(0)
end = time.monotonic() + 5
while any(running(*o) for o in ours) and time.monotonic() < end:
    time.sleep(0.05)
left = [o for o in ours if running(*o)]
print(f"stubs left: {len(left)}")
sys.exit("\n".join(failed) if failed else 0)
"#;
    let out = crate::cdo_slot::owned(&mut crate::clean_env::command("python3"))
        .arg("-c")
        .arg(py)
        .arg(&perf)
        .arg(ZOMBIE_WAIT_CHILD)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("spawn python3");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(text.contains("stubs left: 0"), "{text}");
}

/// The verdict line (PASS, FAIL or HOST UNSTABLE) of a cdo-speed run.
#[cfg(target_os = "linux")]
fn speed_verdict(text: &str) -> String {
    text.lines()
        .rfind(|l| {
            l.contains("cdo-speed: PASS")
                || l.contains("cdo-speed: FAIL")
                || l.contains("cdo-speed: HOST UNSTABLE")
        })
        .unwrap_or_else(|| panic!("a verdict line: {text}"))
        .to_string()
}

#[cfg(target_os = "linux")]
fn speed_json(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("state-/out/speed.json")).unwrap())
        .unwrap()
}

/// ⟨TLS-111⟩ cdo-speed counts user cycles beside instructions, per PMU, and
/// labels a judged row whose sides' clock (user cycles / user s) or cycles per
/// instruction differ beyond x1.15; a label alone fails nothing (a CLOCK row is
/// then judged on its instructions, TLS-168, here equal):
/// - counts split 70/30 over cpu_core and cpu_atom (running 70 % and 30 %, as
///   an unpinned call reads): parsed per PMU and summed, no label;
/// - the same split with cpu_core's cycles running 10 % shorter than its
///   instructions (multiplexed; real perf, forced: 241.0 against 261.7 ms): no
///   call counted. The stub's running % sums past 100, as real perf's does on
///   a hybrid split, and counts;
/// - head's clock x0.83 (STUB_SLOW_HEAD 1.2: more CPU, the same cycles): PASS
///   with `CLOCK` and no `CPI`;
/// - head's cycles per instruction x1.2 (STUB_CPI_HEAD): PASS with `CPI` and no
///   `CLOCK`.
///
/// The stub burns USER time: its first burn loop read the CPU clock, a system
/// call, so ~70 % of its CPU was system time and the clock (cycles per user
/// second) read 9-10 GHz, with false CLOCK labels from the user/system split.
///
/// Mutations (2026-11-21): the running-share check in `perf_counts` disabled ->
/// the 95 % run counted ("a multiplexed count was taken"; red; round 2 replaced
/// that rule, see `speed_perf_parsing_and_warm_judging`); the CLOCK flags
/// appended to `failed` -> "a label failed the run" (red); `clock_cpi_flags`
/// testing `r > band` instead of either way -> no CLOCK on the x0.83 run (red);
/// `kind_total` summing `cpu_core` only -> the cycles-sum assertion (red). Each
/// restored, green. The clock's divisor (user, not user + system seconds) is
/// pinned by `speed_a_warm_clock_row_is_judged_on_instructions_and_keeps_its_wall`.
#[cfg(target_os = "linux")]
#[test]
fn speed_counts_cycles_and_labels_clock_and_cpi() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![("CDO_SPEED_INSTR", "1"), ("CDO_SPEED_PERF", perf.as_str())];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };

    // Counts on both PMUs: parsed per PMU, summed.
    let (dir, code, text) = run(&[("STUB_PERF_SPLIT", "0.3")]);
    assert_eq!(code, Some(0), "{text}");
    let v = speed_verdict(&text);
    assert!(v.contains("(instructions: build x1.0000"), "{text}");
    assert!(!v.contains(" CLOCK:") && !v.contains(" CPI:"), "{text}");
    let json = speed_json(dir.path());
    let build = json["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["call"] == "build" && r["side"] == "base")
        .unwrap()
        .clone();
    let count = |e: &str| build["counts"][e].as_f64().unwrap_or(0.0);
    assert!(
        count("cpu_core/instructions/u") > 0.0
            && count("cpu_atom/instructions/u") > 0.0
            && count("cpu_core/cycles/u") > 0.0
            && count("cpu_atom/cycles/u") > 0.0,
        "per PMU: {build}"
    );
    let cycles = build["cycles"].as_f64().unwrap();
    assert_eq!(
        cycles,
        count("cpu_core/cycles/u") + count("cpu_atom/cycles/u"),
        "{build}"
    );
    assert_eq!(
        build["instr"].as_f64().unwrap(),
        count("cpu_core/instructions/u") + count("cpu_atom/instructions/u"),
        "{build}"
    );
    let (user, sys) = (
        build["user"].as_f64().unwrap(),
        build["sys"].as_f64().unwrap(),
    );
    assert!(
        (user + sys - build["cpu"].as_f64().unwrap()).abs() < 1e-6,
        "{build}"
    );
    let clock = build["clock"].as_f64().unwrap();
    assert!((cycles / user / 1e9 - clock).abs() < 1e-9, "{build}");
    assert!(
        (2.0..4.5).contains(&clock),
        "the stub's ~3 GHz: {clock} {build}"
    );
    assert!(build["cpi"].as_f64().is_some_and(|c| c > 0.0), "{build}");
    assert_eq!(json["clock_band"], 1.15, "{json}");

    // cpu_core's cycles ran shorter than its instructions: multiplexed, no count.
    let (_dir, code, text) = run(&[("STUB_PERF_SPLIT", "0.3"), ("STUB_PERF_MUX", "1")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        speed_verdict(&text)
            .contains("(instructions: no call fully counted; limit x1.02 judges CLOCK rows, advisory on other rows)"),
        "a multiplexed count was taken: {text}"
    );

    // A lower clock on head: labelled CLOCK, still a PASS.
    let (dir, code, text) = run(&[("STUB_SLOW_HEAD", "1.2")]);
    assert_eq!(code, Some(0), "a label failed the run: {text}");
    let v = speed_verdict(&text);
    assert!(
        v.contains("cdo-speed: PASS CLOCK: the sides' clocks (user cycles / user s) differ beyond x1.15 on build x0.8"),
        "{text}"
    );
    assert!(!v.contains(" CPI:"), "{text}");
    let json = speed_json(dir.path());
    assert!(
        !json["clock_labels"].as_array().unwrap().is_empty()
            && json["cpi_labels"].as_array().unwrap().is_empty(),
        "{json}"
    );

    // More cycles per instruction on head: labelled CPI, still a PASS.
    let (_dir, code, text) = run(&[("STUB_CPI_HEAD", "1.2")]);
    assert_eq!(code, Some(0), "a label failed the run: {text}");
    let v = speed_verdict(&text);
    assert!(
        v.contains(" CPI: the sides' cycles per instruction differ beyond x1.15 on build x1.2"),
        "{text}"
    );
    assert!(!v.contains(" CLOCK:"), "{text}");
}

/// ⟨TLS-266⟩ The fake engine child of `speed_close_does_not_wait_on_a_zombie`
/// (a server's code starts with it; `after(s)` follows): it forks a child that
/// waits until the server is gone, then lives s seconds more, but only while
/// its parent is the driver (`@DRIVER@`, the subreaper the driver replaces it
/// with): a killed driver once left these sleeping an hour.
/// `stub_perf_ends_with_its_parent` kills the driver while the server lives.
#[cfg(target_os = "linux")]
const ZOMBIE_WAIT_CHILD: &str = r#"import ctypes, os, sys, threading, time
if os.fork() == 0:
    sys.stdin.close()
    ppid = os.getppid()
    def after(s):
        while os.getppid() == ppid:
            time.sleep(0.01)
        end = time.monotonic() + s
        while os.getppid() == @DRIVER@ and time.monotonic() < end:
            time.sleep(0.05)
        os._exit(0)
"#;

/// ⟨TLS-126 review r2, r3⟩ `Server.close()` waits for the server's live
/// descendants, but not for a finished zombie: on a host whose init does not
/// reap, an orphaned engine child stays a zombie (/proc/<pid> exists) and
/// close() waited 30 + 5 s on it. Made deterministic: the script is imported
/// into a process that makes itself a child subreaper (orphans come to it) and
/// never reaps. Each server's child waits until the server is gone, then lives
/// on a moment:
/// - plain: the child runs 0.5 s more and exits. After close(): the child is a
///   zombie with one thread, and close() took under 10 s;
/// - leader gone first: the child's main thread exits (`pthread_exit`) while a
///   second thread runs 1 s more (stat: Z with 2 threads, asserted before the
///   close). close() must wait for that thread: after it, the zombie has one
///   thread; under 10 s;
/// - kill (sol r1): the child never ends; with `CLOSE_WAIT_S` 0.3 close() kills
///   it, through the pidfd it took when it listed the child (never `os.kill`,
///   which the test records): after close(), a finished zombie. Skipped, said
///   on stdout, where this host has no pidfds (sol r2);
/// - no pidfd (sol r2): `os.pidfd_open` fails with EMFILE: close() must never
///   kill the child by its numeric pid (the test records `os.kill`), leaves it
///   running, and logs "NOT killed: no pidfd (pidfd_open: Too many open files)";
/// - send fails (sol r3): the pidfd is taken but `pidfd_send_signal` raises
///   EPERM: close() logs "NOT killed: pidfd_send_signal: Operation not
///   permitted", never "killed", and the child still runs (skipped with
///   "kill" where there are no pidfds);
/// - `running` with a start time: the live test process counts with its own
///   start time, not with another (a reused pid is not the child it was);
/// - this process adopted every child: pass or fail, a `finally` kills the
///   servers, then drains every child this subreaper actually has (kill, reap,
///   until ECHILD; sol r3: not only the ones it recorded), and says
///   "fixture children left: 0". The fixture processes write to /dev/null,
///   never to the pipes this test reads, so a child that outlived a failure
///   cannot hang the test (sol r2);
/// - forced failure (sol r3, a second run with ZOMBIE_FORCE_FAIL): a case whose
///   precondition can never hold fails 2 s after its server forked a long-lived
///   child, before the test recorded that child: the run fails on the
///   precondition and still leaves no child.
///
/// Each case asserts its precondition (one child listed; the zombie shape).
/// The plain case's child is a zombie before close() starts (TLS-150: a child
/// that had to notice its parent's end once stayed alive past close()'s 30 s
/// under a landing's suite; why is unproven).
///
/// Proofs: (2026-11-25) `running` replaced by `os.path.exists` in close() ->
/// "close() waited 35.1 s on a zombie", after "still alive 30 s" and "survived
/// SIGKILL" (red); restored, green. (Review r3) the one-thread condition dropped
/// from `running` -> the leader-gone case (red); the start-time check dropped ->
/// the start-time case (red); each restored, green. (Sol r1) `kill_child` never
/// using the pidfd -> "kill: close() killed by pid, not through the child's
/// pidfd" (red); the final reaping dropped -> "children left unreaped: [4
/// pids]" (red); each restored, green. (Sol r2, 2026-11-25/26) a numeric
/// `os.kill` put back in `kill_child` for a child with no pidfd -> "no pidfd:
/// close() killed the child ... with no pidfd" (red, 3.1 s); `kill_child`
/// never signalling -> "kill: close() returned with the child at ('S', '1')"
/// (red in 2.6 s, not a hang; no fixture process left); each restored, green.
/// (Sol r3, 2026-11-26) the `finally` back on reaping only the recorded
/// children -> the forced run: "fixture children left: 1" (red, 5.7 s);
/// `kill_child` swallowing the send error again -> "send fails: no warning
/// that the child was left", the log reading "killed" then "survived SIGKILL"
/// (red, 8.5 s); each restored, green. TLS-172 (2026-11-30, no real duration
/// judged): `running` counting every zombie as alive -> "plain: close() waited
/// on a finished child: [... still alive 0.3 s after the close: killed ...]"
/// (red, 5.6 s); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_close_does_not_wait_on_a_zombie() {
    let py = r#"
import ctypes, errno, importlib.machinery, importlib.util, os, signal, subprocess, sys
import tempfile, time
loader = importlib.machinery.SourceFileLoader("cdo_speed", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("cdo_speed", loader))
loader.exec_module(m)
libc = ctypes.CDLL(None, use_errno=True)
if libc.prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
    sys.exit(f"prctl: errno {ctypes.get_errno()}")
def shape(pid):
    f = m.proc_stat(pid)
    return f[0], f[17]  # state, threads
# The child (ZOMBIE_WAIT_CHILD): wait until the server is gone, then live on a
# moment while this process lives.
WAIT = sys.argv[2].replace("@DRIVER@", str(os.getpid()))
CASES = {
    # TLS-150: the child ends at once, a zombie of the server before close()
    # starts; the server's end makes it an orphan zombie. Waiting for the child
    # to notice its parent's end raced close()'s 30 s (it once did not end).
    "plain": "import os, sys\nif os.fork() == 0:\n    os._exit(0)\nsys.stdin.read()",
    "leader gone": WAIT + "    threading.Thread(target=after, args=(1.0,)).start()\n"
                   "    ctypes.CDLL(None).pthread_exit(None)\nsys.stdin.read()",
    # The child never ends by itself: close() kills it after CLOSE_WAIT_S.
    "kill": WAIT + "    after(3600)\nsys.stdin.read()",
    "no pidfd": WAIT + "    after(3600)\nsys.stdin.read()",
    "send fails": WAIT + "    after(3600)\nsys.stdin.read()",
}
# ZOMBIE_FORCE_FAIL: one case whose precondition can never hold, checked 2 s after
# its server forked a child that lives on: the failure path must leave nothing.
FORCED = bool(os.environ.get("ZOMBIE_FORCE_FAIL"))
if FORCED:
    CASES = {"forced": WAIT + "    after(3600)\nsys.stdin.read()"}
def children():
    me = os.getpid()
    return [int(c) for f in os.listdir(f"/proc/{me}/task")
            for c in open(f"/proc/{me}/task/{f}/children").read().split()]
def drain():
    # Every child this subreaper has, adopted ones included (a grandchild comes
    # here when its parent dies): kill it and reap it, until there is none (ECHILD).
    while True:
        for c in children():
            try:
                real_kill(c, 9)
            except OSError:
                pass
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            return
        if not pid:
            time.sleep(0.01)
# The real-pidfd case needs pidfds here; without them it is skipped, said.
try:
    os.close(os.pidfd_open(os.getpid()))
    no_pidfds = None
except (AttributeError, OSError) as e:
    no_pidfds = f"{type(e).__name__}: {e}"
real_kill = os.kill
pid_kills, adopted, servers = [], [], []
os.kill = lambda pid, sig: (pid_kills.append(pid), real_kill(pid, sig))
def server(code):
    d = tempfile.mkdtemp()
    s = m.Server.__new__(m.Server)
    s.name, s.root = "z", tempfile.mkdtemp(dir=d)
    s.err = open(os.path.join(d, "err"), "wb")
    # Not this process's stdout/stderr: the pipes the test reads to its end, which
    # a child that outlived a failure would hold open (the test would hang).
    s.p = subprocess.Popen([sys.executable, "-c", code], stdin=subprocess.PIPE,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    servers.append(s.p)
    return s
def check():
    for name, code in CASES.items():
        if name in ("kill", "send fails") and no_pidfds:
            print(f"skip {name}: pidfds unavailable here ({no_pidfds})")
            continue
        s = server(code)
        want = {"leader gone": ("Z", "2"), "plain": ("Z", "1")}.get(name, ("S", None))
        if FORCED:
            want = ("never", "a state")
        end = time.monotonic() + (2 if FORCED else 60)
        while time.monotonic() < end:
            kids = m.descendants(s.p.pid)
            if len(kids) == 1 and (want[1] is None or shape(kids[0]) == want):
                break
            time.sleep(0.01)
        else:
            sys.exit(f"{name}: precondition: one child"
                     f"{' (Z, 2 threads)' * (want[1] is not None)}, "
                     f"got {[(k, shape(k)) for k in kids]}")
        kid = kids[0]
        adopted.append(kid)
        # TLS-172: no case is judged on close()'s real duration. The plain zombie
        # must never enter close()'s wait (its sleeps are counted; a 0.3 s limit
        # turns a wait into a "still alive" kill); the leader-gone case may wait
        # for its thread, up to a limit no host stall reaches.
        s.CLOSE_WAIT_S = {"leader gone": 600}.get(name, 0.3)
        sleeps, real_time = [], m.time
        m.time = type("Clock", (), {
            "monotonic": staticmethod(real_time.monotonic),
            "sleep": staticmethod(lambda d: (sleeps.append(d), real_time.sleep(d)))})
        logged, real_log = [], m.log
        real_open = getattr(os, "pidfd_open", None)
        real_send = getattr(signal, "pidfd_send_signal", None)
        m.log = lambda msg: (logged.append(msg), real_log(msg))
        if name == "no pidfd":
            # pidfd_open fails (EMFILE): close() must never kill by the numeric pid.
            def no_pidfd(pid):
                raise OSError(errno.EMFILE, "Too many open files")
            os.pidfd_open = no_pidfd
        if name == "send fails":
            # The pidfd is taken, but the signal is refused: no "killed" claim.
            def refused(fd, sig):
                raise PermissionError(errno.EPERM, "Operation not permitted")
            signal.pidfd_send_signal = refused
        try:
            s.close()
        finally:
            os.pidfd_open, m.log, m.time = real_open, real_log, real_time
            if real_send is not None:
                signal.pidfd_send_signal = real_send
        if name in ("no pidfd", "send fails"):
            why = {"no pidfd": "no pidfd (pidfd_open: Too many open files)",
                   "send fails": "pidfd_send_signal: Operation not permitted"}[name]
            if kid in pid_kills or shape(kid)[0] == "Z":
                sys.exit(f"{name}: close() killed the child {kid}")
            if not any(f"NOT killed: {why}" in l for l in logged):
                sys.exit(f"{name}: no warning that the child was left ({why}): {logged}")
            if any(l.endswith("the close: killed") for l in logged):
                sys.exit(f"{name}: close() said it killed a child it did not: {logged}")
            continue
        if name == "kill":
            # The kill is said, then its effect awaited: close()'s own 5 s after
            # SIGKILL is production's; a stalled host only makes this wait longer.
            if not any(l.endswith("the close: killed") for l in logged):
                sys.exit(f"{name}: close() did not say it killed the child: {logged}")
            end = time.monotonic() + 120
            while shape(kid) != ("Z", "1") and time.monotonic() < end:
                time.sleep(0.05)
        elif any("still alive" in l for l in logged):
            sys.exit(f"{name}: close() waited on a finished child: {logged}")
        if name == "plain" and sleeps:
            sys.exit(f"{name}: close() waited on a zombie ({len(sleeps)} sleeps)")
        if shape(kid) != ("Z", "1"):
            sys.exit(f"{name}: close() returned with the child at {shape(kid)}, not a "
                     "finished zombie (Z, 1 thread)")
        if name == "kill" and kid in pid_kills:
            sys.exit(f"{name}: close() killed by pid, not through the child's pidfd")
    me = os.getpid()
    if not m.running(me, m.proc_start(me)) or m.running(me, "0"):
        sys.exit("running: the start time is not checked")
try:
    check()
finally:
    # Pass or fail: every fixture process is killed and reaped (this process
    # adopted the children), so nothing outlives the test.
    os.kill = real_kill
    for p in servers:
        p.kill()
        p.wait()
    drain()
    left = children()
    print(f"fixture children left: {len(left)}", flush=True)
    if left:
        sys.exit(f"children left unreaped: {left}")
print("ok")
"#;
    let run = |force: bool| {
        let mut cmd = crate::clean_env::command("python3");
        if force {
            cmd.env("ZOMBIE_FORCE_FAIL", "1");
        }
        let out = cmd
            .args(["-c", py])
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg(ZOMBIE_WAIT_CHILD)
            .env("ALSEM_SPEED_CACHE", "/nonexistent/cdo-speed-cache")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    };
    let (ok, text) = run(false);
    assert!(
        ok && text.contains("fixture children left: 0") && text.contains("ok"),
        "{text}"
    );
    // Sol r3: a precondition that fails after the server forked: the failure
    // path kills and reaps that unrecorded child too.
    let (ok, text) = run(true);
    assert!(
        !ok && text.contains("forced: precondition") && text.contains("fixture children left: 0"),
        "{text}"
    );
}

/// ⟨TLS-111⟩ cdo-speed's perf parsing and warm-up judging, called directly
/// (the script imported):
/// - only `instructions` and `cycles`, once each per PMU, reach perf (both are
///   fixed counters, so nothing multiplexes), as one perf group per PMU
///   (TLS-130); any other event, or one twice, is refused;
/// - `perf_counts` on REAL perf output (server1, perf 7.0.14): a hybrid split
///   whose running shares sum to 116 %, a pinned call whose atom rows are
///   `<not counted>` (0 ns, 0.00), and `true`'s truncated 93 + 6 count; a
///   multiplexed run (cpu_core's cycles ran 241.0 ms, its instructions 261.7)
///   and an event's row given twice do not, nor (review r2, sol) a positive
///   count at 0 ns or a `<not counted>` row at a running time; on one PMU, equal
///   running times count and unequal ones do not;
/// - `judge_warm` keeps a row judged after pass 2 judged when the extra pair's
///   samples pull its median base CPU under the cutoff (review r1, sol);
/// - `covers` is one-sided with a cap: real CDO calls (A/A run of f7da9a93)
///   reading +2.6-2.7 % (build 184.41 s against 179.63 s CPU) count, as do short
///   calls 25 ms short or 22 ms over; 5.4 % or 40 % short and +11 % (over the
///   x1.10 cap) do not.
///
/// Mutations (2026-11-21): the kind check dropped from `perf_event_args` ->
/// `cpu_core/cache-misses/u` accepted (red). Round 2: the equal-running-time
/// check off -> "multiplexed: counted" (red); the duplicate-row check off -> "a
/// row twice: counted" (red); `judge_warm` ignoring `keep_judged` -> "a row
/// judged after pass 2 lost its judgment" (red). Each restored, green. Round 3:
/// the 0-ns check off -> "a count at 0 ns: counted" (red); the `<not counted>`
/// check off -> "<not counted> at a running time: counted" (red). Each
/// restored, green. Round 4: the old two-sided 2 % band -> "covers(184.41,
/// 179.63) is False" (red); the cap dropped -> "covers(200.0, 179.63) is True"
/// (red). Each restored, green. TLS-130 review r1 (2026-11-25): `:D` dropped
/// from `perf_event_args` -> "not one pinned perf group per PMU" (red); the
/// `<not counted>`-at-0.00-% rule dropped -> "a pinned group without counters:
/// counted" (red). Each restored, green. TLS-143 (2026-11-30): `perf_parse`'s
/// -v count and running check off -> "a -v count unlike its row: counted"
/// (red); its duplicate -v line check off -> "a -v line twice: counted" (red).
/// Each restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_perf_parsing_and_warm_judging() {
    let py = r#"
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cdo_speed", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("cdo_speed", loader))
loader.exec_module(m)
if m.perf_event_args(m.HYBRID_EVENTS) != [
        "-e", "{cpu_core/instructions/u,cpu_core/cycles/u}:D",
        "-e", "{cpu_atom/instructions/u,cpu_atom/cycles/u}:D"]:
    sys.exit(f"not one pinned perf group per PMU: {m.perf_event_args(m.HYBRID_EVENTS)}")
if m.perf_event_args(m.PLAIN_EVENTS) != ["-e", "{instructions:u,cycles:u}:D"]:
    sys.exit(f"not one pinned perf group: {m.perf_event_args(m.PLAIN_EVENTS)}")
for bad in (m.HYBRID_EVENTS + ("cpu_core/cache-misses/u",),
            ("cpu_core/cycles/u", "cpu_core/cycles/u"),
            ("instructions:u", "cycles:u", "branches:u")):
    try:
        m.perf_event_args(bad)
    except ValueError:
        continue
    sys.exit(f"accepted {bad}")

# Real `perf stat --no-scale -x,` output, perf 7.0.14 on server1 (2026-11-21).
split = (  # attached (-p) to a process starting threads; shares sum to 116 %
    "9296421848,,cpu_core/instructions/u,1025384631,85.00,,\n"
    "2696136676,,cpu_core/cycles/u,1025384631,85.00,,\n"
    "1784288134,,cpu_atom/instructions/u,240884042,31.00,,\n"
    "539680691,,cpu_atom/cycles/u,240884042,31.00,,\n")
pinned = (  # on the P-cores only: the atom rows not counted
    "519833560432,,cpu_core/instructions/u,134502078026,100.00,,\n"
    "234607557207,,cpu_core/cycles/u,134502078026,100.00,,\n"
    "<not counted>,,cpu_atom/instructions/u,0,0.00,,\n"
    "<not counted>,,cpu_atom/cycles/u,0,0.00,,\n")
truncated = (  # `true`, 93.7 % and 6.3 % printed 93 and 6 (summing to 99)
    "145690,,cpu_core/instructions/u,2590713,93.00,,\n"
    "362574,,cpu_core/cycles/u,2590713,93.00,,\n"
    "0,,cpu_atom/instructions/u,173406,6.00,,\n"
    "0,,cpu_atom/cycles/u,173406,6.00,,\n")
muxed = (  # 16 more events on cpu_core force multiplexing: its two differ
    "2283271690,,cpu_core/instructions/u,261738976,47.00,,\n"
    "615183361,,cpu_core/cycles/u,240993765,43.00,,\n"
    "977709388,,cpu_atom/instructions/u,131670406,27.00,,\n"
    "298829742,,cpu_atom/cycles/u,131670406,27.00,,\n")
# TLS-130 review r1, perf 7.0.14 on server1 (2026-11-25, probe-pinned-2026-11-25.log):
# attached beside a competing pinned group, cpu_core's pinned group got no counters.
pinned_lost = (
    "<not counted>,,cpu_core/instructions/u,0,100.00,,\n"
    "<not counted>,,cpu_core/cycles/u,0,100.00,,\n"
    "1841531994,,cpu_atom/instructions/u,669085616,62.00,,\n"
    "540300573,,cpu_atom/cycles/u,669085616,62.00,,\n")
cases = [
    ("hybrid split", split, True),
    ("pinned, atom not counted", pinned, True),
    ("a pinned group without counters", pinned_lost, False),
    ("whole-percent truncation", truncated, True),
    ("multiplexed", muxed, False),
    ("a row twice", split + "5,,cpu_core/cycles/u,1025384631,85.00,,\n", False),
    ("a count at 0 ns", split.replace(",1025384631,", ",0,"), False),
    ("<not counted> at a running time",
     pinned.replace("<not counted>,,cpu_atom/instructions/u,0,", "<not counted>,,cpu_atom/instructions/u,5,")
           .replace("<not counted>,,cpu_atom/cycles/u,0,", "<not counted>,,cpu_atom/cycles/u,5,"), False),
]
for name, text, ok in cases:
    got = m.perf_counts(text, m.HYBRID_EVENTS)
    if (got is not None) != ok:
        sys.exit(f"{name}: {'refused' if ok else 'counted'}: {text!r}")
if m.perf_counts(split, m.HYBRID_EVENTS)["cpu_atom/cycles/u"] != 539680691:
    sys.exit("per-PMU count misread")
plain = "10,,instructions:u,{a},100.00,,\n20,,cycles:u,{b},100.00,,\n"
if m.perf_counts(plain.format(a=500, b=500), m.PLAIN_EVENTS) is None:
    sys.exit("one PMU, equal running times, refused")
if m.perf_counts(plain.format(a=500, b=450), m.PLAIN_EVENTS) is not None:
    sys.exit("one PMU, unequal running times, counted")

# TLS-143: perf -v's lines, real (`perf stat -v` of `true`, perf 7.0.14 on
# server1, 2026-11-30): each event's exact enabled and running ns.
verbose = ("cpu_core/instructions/u: 239560 967437 967437\n"
           "cpu_core/cycles/u: 633507 967437 967437\n"
           "cpu_atom/instructions/u: 0 967437 0\n"
           "cpu_atom/cycles/u: 0 967437 0\n"
           "239560,,cpu_core/instructions/u,967437,100.00,,\n"
           "633507,,cpu_core/cycles/u,967437,100.00,,\n"
           "<not counted>,,cpu_atom/instructions/u,0,0.00,,\n"
           "<not counted>,,cpu_atom/cycles/u,0,0.00,,\n")
got = m.perf_parse(verbose, m.HYBRID_EVENTS)
if got is None or got[2] != dict.fromkeys(m.HYBRID_EVENTS, 967437):
    sys.exit(f"perf -v's enabled times misread: {got}")
if m.perf_parse(split, m.HYBRID_EVENTS)[2] != {}:
    sys.exit("enabled times read from a CSV without perf -v's lines")
for name, text in [
    ("a -v count unlike its row", verbose.replace(": 239560 ", ": 239561 ")),
    ("a -v running time unlike its row", verbose.replace("967437 967437\ncpu_core/c",
                                                         "967437 967436\ncpu_core/c")),
    ("a -v line twice", "cpu_atom/cycles/u: 0 967437 0\n" + verbose),
]:
    if name != "a -v line twice" and text == verbose:
        sys.exit(f"precondition: {name}: the break applied")
    if m.perf_parse(text, m.HYBRID_EVENTS) is not None:
        sys.exit(f"{name}: counted")

# judge_warm: base CPU 20, 20, then 5, 5 (median 12.5 under the 15 s cutoff).
recs = []
for p, (b, h) in enumerate([(20, 27), (20, 13), (5, 6), (5, 4)]):
    for side, cpu in (("base", b), ("head", h)):
        recs.append(dict(call="warm-tests", side=side, round=0, warm_pass=p, wall=cpu,
                         cpu=cpu, sha="", load=1.0))
two = m.judge_warm(recs[:4])
if not two[0]["judged"]:
    sys.exit("judged after pass 2: precondition")
if m.judge_warm(recs)[0]["judged"]:
    sys.exit("precondition: the cutoff unjudges it on four passes")
if not m.judge_warm(recs, {"warm-tests"})[0]["judged"]:
    sys.exit("a row judged after pass 2 lost its judgment on the extra samples")

# covers(running s, CPU s): real CDO calls (A/A run of f7da9a93, aa3), and the
# one-sided band's edges.
for running, cpu, ok in [
    (184.41, 179.63, True),   # build: +2.7 %, read on every multi-threaded call
    (136.91, 133.38, True),   # warm-tests: +2.6 %
    (0.475, 0.5, True),       # a short call 25 ms short (ticks)
    (0.522, 0.5, True),       # 22 ms over
    (170.0, 179.63, False),   # 5.4 % short: counters missed part of the call
    (0.24, 0.4, False),       # 40 % short (the stub's STUB_PERF_COVER 0.6)
    (200.0, 179.63, False),   # +11 %: over the sanity cap
    (None, 1.0, False),
]:
    if m.covers(running, cpu) != ok:
        sys.exit(f"covers({running}, {cpu}) is {not ok}")
print("ok")
"#;
    let out = crate::clean_env::command("python3")
        .args(["-c", py])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        // Only imported (nothing runs), but the rule above holds for every use.
        .env("ALSEM_SPEED_CACHE", "/nonexistent/cdo-speed-cache")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.contains("ok"), "{text}");
}

/// ⟨TLS-111, note §5.2⟩ A judged warm-up row that fails while its two passes
/// disagree beyond x1.25 gets ONE more flipped pair. The stub's positional
/// factor is off (STUB_SECOND_FACTOR 1), and head's warm-tests costs a set
/// factor per pass (STUB_TESTS_HEAD_BY_PASS):
/// - 1.0, 2.4, then 1.0, 2.4: x1.55 fails with passes x1.0/x2.4; the added pair's
///   same-order passes agree: judged on all four, FAIL, the verdict saying why
///   the pair was added; never a fifth pass;
/// - 1.0, 3.0, then 1.0, 1.0: passes 2 and 4 still disagree: HOST UNSTABLE,
///   exit 2, no rounds; speed.json says `verdict` HOST UNSTABLE and lists it in
///   `failed` (a `not failed` reader never sees a pass); a `FAIL:` line names
///   it; cdo-gate's summary shows a FAILED speed row, which alone fails the gate
///   with every other phase green;
/// - 2.0, 2.0: a failure both passes agree on adds nothing and fails.
///
/// ⟨TLS-126⟩ Robust to CPU ticks: every run's base burns 0.05 s (5 ticks) more
/// in both judged calls (STUB_EXTRA_S), the direction that failed a gate, and
/// each margin below still holds with a further -1..+4 ticks on every one of
/// the 8 readings (worst cases): the first run (STUB_BUILD_S 0.8) pair x1.38
/// against 1.3, same-order spread x1.13 against 1.25; the second pair x1.39;
/// the third x1.61. Proof (2026-11-24): the first run back on 1.0, 2.0, 1.0,
/// 1.7 at 0.4 s -> warm-tests x1.259 (x0.891/x1.778), no extra pair, PASS
/// (red); restored, green.
///
/// Mutations (2026-11-21, on the values then: 1.0, 2.0, 1.0, 1.7 / 1.0 / 1.5):
/// `contradicted` ignoring the spread -> the agreeing
/// failure starts "warm-up 3 of 4" (red); `same_order_disagree` comparing
/// passes i and i + 1 instead of i and i + 2 -> the agreeing re-measure reads
/// HOST UNSTABLE, exit 2 (red); HOST UNSTABLE's `return 2` dropped -> the
/// still-disagreeing run PASSes, exit 0, on its four-pass mean x1.19 (red); the
/// extra pair allowed after pass 4 too (`p == passes >= 2`, `passes += 2`) ->
/// "warm-up 5 of 6" (red). Round 2: HOST UNSTABLE left out of `failed` -> the
/// `failed` assertion (red); `verdict` from `failed` alone -> "FAIL" (red); the
/// `FAIL:` lines printed only after the HOST UNSTABLE return -> no "FAIL: HOST
/// UNSTABLE:" line (red). Each restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_adds_one_flipped_pair_on_a_contradicted_failure() {
    let run = |by_pass: &str, build_s: &str| {
        let dir = tempfile::tempdir().unwrap();
        let (code, text) = speed_with_stub(
            dir.path(),
            "1.0",
            &[],
            &[
                ("STUB_SECOND_FACTOR", "1.0"),
                ("STUB_TESTS_HEAD_BY_PASS", by_pass),
                ("STUB_BUILD_S", build_s),
                ("STUB_EXTRA_S", "0.05:0"),
            ],
        );
        (dir, code, text)
    };

    // Contradicted, then the same orders agree: judged on four passes.
    let (dir, code, text) = run("1.0,2.4,1.0,2.4", "0.8");
    assert_eq!(code, Some(1), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: FAIL")
            && v.contains("(one more flipped warm-up pair: a failure its passes contradicted beyond x1.25: warm-tests cpu x")
            && v.contains("the same-order passes agree, judged on 4 passes)"),
        "{text}"
    );
    assert!(
        text.contains("FAIL: warm-tests: CPU time x1.") && text.contains("warm-up, 4 pass(es))"),
        "{text}"
    );
    assert!(
        text.contains("warm-up 4 of 4") && !text.contains("warm-up 5"),
        "exactly one pair added: {text}"
    );
    let json = speed_json(dir.path());
    assert_eq!(json["warm_samples"], 4, "{json}");
    assert_eq!(json["warm_samples_asked"], 2, "{json}");
    assert_eq!(json["verdict"], "FAIL", "{json}");
    let tests = json["warm_rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["call"] == "warm-tests")
        .unwrap()
        .clone();
    let rs: Vec<f64> = tests["cpu"]["ratios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect();
    assert_eq!(rs.len(), 4, "{tests}");
    let want = rs.iter().product::<f64>().powf(0.25);
    assert!(
        (tests["cpu"]["ratio"].as_f64().unwrap() - want).abs() < 1e-9,
        "the geometric mean of all four: {tests}"
    );
    assert!(text.contains("round 1:"), "the rounds ran: {text}");

    // Still contradicted: HOST UNSTABLE, exit 2, never a PASS.
    let (dir, code, text) = run("1.0,3.0,1.0,1.0", "0.4");
    assert_eq!(code, Some(2), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: HOST UNSTABLE")
            && v.contains("the same-order passes still disagree: warm-tests cpu passes 2 and 4"),
        "{text}"
    );
    assert!(
        !text.contains("cdo-speed: PASS") && !text.contains("round 1:"),
        "{text}"
    );
    let json = speed_json(dir.path());
    assert!(
        !json["host_unstable"].as_array().unwrap().is_empty(),
        "{json}"
    );
    // Never green to a reader of `failed` (review r1, sol and Fable).
    assert_eq!(json["verdict"], "HOST UNSTABLE", "{json}");
    assert!(
        json["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f.as_str().unwrap().starts_with("HOST UNSTABLE")),
        "{json}"
    );
    assert!(text.contains("cdo-speed: FAIL: HOST UNSTABLE: "), "{text}");
    // cdo-gate's summary: a failed speed row naming it, with every other phase
    // green: the speed phase alone fails the gate.
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("speed.status"), "2 600\n").unwrap();
    std::fs::write(logs.join("speed.log"), text.as_bytes()).unwrap();
    for phase in [
        "program_resolve_harness",
        "lsp",
        "l4_summary_differential",
        "lib_cdo",
        "output_cdo",
    ] {
        std::fs::write(logs.join(format!("{phase}.status")), "0 10\n").unwrap();
        std::fs::write(
            logs.join(format!("{phase}.log")),
            "test result: ok. 3 passed; 0 failed; 0 ignored\n",
        )
        .unwrap();
    }
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(format!("--summary={}", logs.display()))
        .output()
        .unwrap();
    let summary = String::from_utf8_lossy(&out.stdout);
    let speed_row = summary
        .lines()
        .find(|l| l.starts_with("cdo-gate:   speed "))
        .unwrap_or_else(|| panic!("a speed row: {summary}"));
    assert!(
        speed_row.contains("FAILED (2)") && speed_row.contains("HOST UNSTABLE"),
        "{speed_row}"
    );
    assert_eq!(
        summary
            .lines()
            .filter(|l| l.starts_with("cdo-gate:   ") && l.contains(" ok "))
            .count(),
        5,
        "precondition: every other phase green: {summary}"
    );
    assert!(!out.status.success(), "{summary}");

    // Both passes agree on the failure: nothing added, FAIL.
    let (_dir, code, text) = run("2.0,2.0", "0.4");
    assert_eq!(code, Some(1), "{text}");
    assert!(
        speed_verdict(&text).starts_with("cdo-speed: FAIL")
            && !text.contains("one more flipped")
            && !text.contains("warm-up 3"),
        "{text}"
    );
    assert!(text.contains("warm-up, 2 pass(es))"), "{text}");
}

/// ENG-110 r2: an `OSError` in cdo-speed's IR rows (a dead pipe: the stub's IR server
/// closes its stdin), after the judged timing, labels the verdict and never fails or stops
/// the run. Mutation: the catch narrowed to `(CallFailed, SystemExit)` -> red.
/// ⟨TLS-323⟩ An IR server that refuses `initialize` is closed before the verdict.
#[cfg(target_os = "linux")]
#[test]
fn speed_ir_rows_never_fail_the_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &[("STUB_IR_DEAD", "1")]);
    assert_eq!(code, Some(0), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: PASS") && v.contains("IR ROWS NOT RUN (BrokenPipeError"),
        "{text}"
    );
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &[("STUB_IR_DEAD", "refuse")]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("IR ROWS NOT RUN (SystemExit"), "{text}");
    let closed = std::fs::read_to_string(dir.path().join("state-/ir-closed"));
    assert_eq!(closed.unwrap_or_default(), "in time", "{text}");
}

/// ⟨TLS-111 review r1⟩ The extra pair judges EVERY failure in side order, and
/// may clear one:
/// - cross-row: warm-tests triggers (1.0, 2.4) and settles (1.0, 2.4), while the
///   build failed after pass 2 with agreeing passes (x1.8, x1.8) and reads x0.9
///   in the extra pair: its four-pass mean (x1.27) would pass it, but its
///   same-order passes disagree (x1.8/x0.9): HOST UNSTABLE naming the build;
/// - side order: the stub's positional factor ON (x1.5 for the second of a
///   pair), head's warm-tests x2.0 in every pass: per-pass ratios ~x1.33, ~x3.0,
///   ~x1.33, ~x3.0, so passes 3 and 4 agree with 1 and 2 only in the same side
///   order: FAIL judged on four passes, never HOST UNSTABLE;
/// - agree, then PASS (`speed_agree_then_pass`): the pair fails with
///   contradicting passes; passes 3 and 4 agree with them; the four-pass mean
///   PASSes, saying the pair was added.
///
/// ⟨TLS-126⟩ Robust to CPU ticks (10 ms; a 0.4 s burn read 1 and 2 ticks high
/// in a failing gate). The cross-row and side-order runs stay on CPU, the
/// extra pair's CPU path; base burns 0.05 s (5 ticks) more in both judged calls
/// of every pass (STUB_EXTRA_S), the direction that failed the gate, and each
/// margin still holds with a further -1..+4 ticks on every one of the 8
/// readings (worst cases): cross-row (STUB_BUILD_S 0.8) warm-tests' pair x1.38
/// against 1.3, its same-order spread x1.13 against 1.25, the build's pair
/// x1.61 and its same-order spread x1.78 (it must pass 1.25); side order (0.4 s)
/// the pair x1.67, the same-order spread x1.16. Proofs (2026-11-24): cross-row
/// back on its old values (1.0, 2.0, 0.9, 1.8; build 1.4, 1.4, 0.9, 0.9; 0.4 s)
/// -> warm-tests x1.289 and the build x1.267, both under 1.3: no extra pair,
/// PASS, exit 0 (red); side order back on x1.4 -> x1.270 (x0.864/x1.867), no
/// extra pair, PASS (red); each restored, green.
///
/// Mutations (2026-11-21, round 2, on the values then): the same-order check
/// over the triggering failures only (round 1's code) -> the cross-row run
/// exits 1, not 2 (red); passes 3 and 4 in the wrong side order (`first` base
/// in passes 1 and 4, the flip in passes 2 and 3) -> the side-order run reads
/// HOST UNSTABLE, passes 1 and 3 x0.933/x2.073 (red). Each restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_extra_pair_judges_every_failure_in_side_order() {
    let run = |env: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], env);
        (dir, code, text)
    };

    // Cross-row: the build's failure must agree too.
    let (_dir, code, text) = run(&[
        ("STUB_SECOND_FACTOR", "1.0"),
        ("STUB_TESTS_HEAD_BY_PASS", "1.0,2.4,1.0,2.4"),
        ("STUB_BUILD_HEAD_BY_PASS", "1.8,1.8,0.9,0.9"),
        ("STUB_BUILD_S", "0.8"),
        ("STUB_EXTRA_S", "0.05:0"),
    ]);
    assert_eq!(code, Some(2), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: HOST UNSTABLE") && v.contains("build cpu passes 1 and 3"),
        "{text}"
    );

    // Side order: passes 3 and 4 repeat passes 1 and 2's.
    // TLS-126: the stub writes no IR report here, so the IR rows' label shows
    // (the control of `speed_agree_then_pass`'s "no label").
    let (_dir, code, text) = run(&[
        ("STUB_TESTS_HEAD_BY_PASS", "2.0,2.0,2.0,2.0"),
        ("STUB_EXTRA_S", "0.05:0"),
        ("STUB_IR_NO_REPORT", "1"),
    ]);
    assert_eq!(code, Some(1), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: FAIL")
            && v.contains("the same-order passes agree, judged on 4 passes)")
            && v.contains(
                "IR WARM REPORT BREACH (head: IR: FAIL no report file (the cache path never ran))"
            ),
        "{text}"
    );

    speed_agree_then_pass();
}

/// The "agree, then PASS" run of the test above.
///
/// ⟨TLS-126⟩ Judged on WALL time, from seconds the stub declares (exact), not
/// on CPU. The scenario's window is narrow by its own geometry: the pair's
/// mean over the limit, the four-pass mean under it, and passes 1/3 and 2/4
/// within x1.25 leave at most ~4.5 % on any of them (m^5 <= 1.25). A CPU
/// reading comes in 10 ms ticks, and a 0.4 s burn read 2 ticks (5 %) high
/// under load: with head 0.9, 2.0, 0.8, 1.7 on CPU the pair read x1.293
/// against the 1.3 limit and never added the extra pair (the flake). Here both
/// sides' judged calls declare 8 s (STUB_SLEEP_S) and head's warm-tests 4, 8, 2
/// and 5.4 s more: wall x1.48, x1.95, x1.24, x1.64 by pass; the pair x1.70
/// FAILs (limit 1.6) with contradicting passes (x1.32), the four-pass mean
/// x1.56 PASSes, the same-order spreads are x1.19; a tick moves a ratio 0.1 %.
/// The run carries the worst tick errors itself (STUB_EXTRA_S): base burns
/// 0.05 s more in passes 1 and 2 (lowering the pair), head in passes 3 and 4
/// (raising the four-pass mean). With a further -2..+3 ticks on every reading
/// the worst cases are: the pair x1.68 against 1.6, the four-pass mean x1.57,
/// the same-order spread x1.22 against 1.25, the contradiction x1.30.
///
/// Proofs (2026-11-24): the run on CPU as before (head 0.9, 2.0, 0.8, 1.7, no
/// declared seconds), base +0.05 s -> warm-tests x1.224 (x0.822/x1.822 by
/// pass), no extra pair, plain PASS: the failing gate's verdict shape (its own
/// numbers were x0.878/x1.905) (red); on declared wall, green. Redone by Edit
/// on the finished helper (old values and `cpu` put back) -> x1.203, plain PASS
/// (red); restored, green.
///
/// The IR report: the stub's `report_line` made a no-op by Edit -> `PASS IR
/// WARM REPORT BREACH (head: IR: FAIL no report file ...)` (red); restored,
/// green. The side-order run above keeps the label pinned (STUB_IR_NO_REPORT).
/// The `end` line comes from the stub's child after the server exits, as the
/// engine child's does: `Server.close()`'s wait for the server's descendants
/// deleted (scripts/cdo-speed) -> each child killed, `IR WARM REPORT BREACH
/// (base: IR: FAIL start without end ...; head: ...)` (red); restored, green.
/// Re-run 2026-11-25 on the final shape (one fork, `end` 0.1 s after the
/// server, close() skipping zombies): red the same way; restored, green.
/// (Sol r1) The label's absence alone passed an IR row that never ran: with
/// `ir_build_rows` returning "" at once, the verdict read a plain PASS, and the
/// report check failed ("base's warm IR report ...: No such file") (red, this
/// run made first for the proof); restored, green.
#[cfg(target_os = "linux")]
fn speed_agree_then_pass() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_SLEEP_S", "8"),
            ("STUB_TESTS_HEAD_SLEEP_BY_PASS", "4,8,2,5.4"),
            ("STUB_EXTRA_S", "0.05:0,0.05:0,0:0.05,0:0.05"),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: PASS")
            && v.contains("a failure its passes contradicted beyond x1.25: warm-tests wall")
            // TLS-126: the stub writes the IR report as the engine does.
            && !v.contains("IR WARM REPORT BREACH")
            && !v.contains("IR ROWS NOT RUN")
            && v.contains("the same-order passes agree, judged on 4 passes)"),
        "{text}"
    );
    assert_eq!(speed_json(dir.path())["verdict"], "PASS");
    // TLS-126 sol r1: the label's absence is not enough (an IR row that never
    // ran writes none either): both warm builds wrote a report with one start
    // and one end of the same process, and disk hits.
    for side in ["base", "head"] {
        let path = dir.path().join(format!("state-/out/ir-warm-{side}.jsonl"));
        let rep = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{side}'s warm IR report {}: {e}\n{text}", path.display()));
        let lines: Vec<serde_json::Value> = rep
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(
            lines.len() == 2
                && lines[0]["event"] == "start"
                && lines[1]["event"] == "end"
                && lines[0]["pid"] == lines[1]["pid"]
                && lines[1]["counters"]["disk_hits"].as_u64().unwrap_or(0) > 0,
            "{side}: {rep}"
        );
    }
    // The four IR rows' report children (among others: the slot's helpers) came
    // to the reaper, and it reaped them all (`speed_with_stub`: 0 left).
    let reaped: u32 = text
        .split("stub-reaper: reaped ")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("the reaper's line: {text}"));
    assert!(reaped >= 4, "{text}");
}

/// ⟨TLS-111 review r1⟩ A wall-time failure adds the pair too, and one warm-up
/// pass never does:
/// - wall (the stub clock: wall is each call's CPU plus the seconds the stub
///   declares, `stubSleptS`; real sleeps here once read 3.92 s for 1.4 s under a
///   peer's CDO gate): both sides' judged calls declare 1 s, and head's
///   warm-tests 4 s more in passes 2 and 4 only, CPU equal: wall x3.9 against
///   x1 fails with contradicting passes; the pair agrees: FAIL on wall, four
///   passes;
/// - `--warm-samples 1`, head's warm-tests x2.0: FAIL, no pair (one pass has no
///   second to contradict it).
///
/// Mutations (2026-11-21, round 2): `warm_failures` judging CPU only -> no pair
/// on the wall failure (red); restored, green; redone with declared sleeps
/// (round 6), red again, restored, green. The one-pass case has no proof
/// of its own: the `p == passes == 2` guard is redundant there (one ratio has
/// no spread, so `contradicted` adds nothing), so no single break turns it red.
#[cfg(target_os = "linux")]
#[test]
fn speed_extra_pair_on_wall_and_never_with_one_pass() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_SLEEP_S", "1"),
            ("STUB_TESTS_HEAD_SLEEP_BY_PASS", "0,4,0,4"),
        ],
    );
    assert_eq!(code, Some(1), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.contains("contradicted beyond x1.25: warm-tests wall x")
            && !v.contains("warm-tests cpu x")
            && v.contains("the same-order passes agree, judged on 4 passes)"),
        "{text}"
    );
    assert!(
        text.contains("FAIL: warm-tests: wall time x") && text.contains("warm-up, 4 pass(es); "),
        "{text}"
    );

    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &["--warm-samples", "1"],
        &[
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_TESTS_HEAD_BY_PASS", "2.0"),
        ],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("FAIL: warm-tests: CPU time x")
            && !text.contains("one more flipped")
            && !text.contains("warm-up 2"),
        "{text}"
    );
}

/// ⟨TLS-168⟩ Owner decision q-20261128T044232-d365aaec: a judged row labelled
/// CLOCK is judged on its instructions (at most x1.02 passes); its CPU limit
/// does not decide it. On the warm-up's parallel rows the WALL limit still
/// judges (lost parallelism shows there, instructions do not see it). The
/// strict boundaries, each a case (the stub clock: wall is each call's CPU):
/// - head's clock x0.67 (STUB_SLOW_HEAD 1.5: x1.5 CPU, the same cycles and
///   instructions): PASS, "JUDGED ON INSTRUCTIONS" naming the build, its
///   instructions x1.0000, the clock and the CPU x1.50 it did not judge;
///   `clock_judged` and the row's `clock_judgment` in speed.json; warm-tests'
///   CPU passes contradict (x2.25/x1.0, the stub's positional factor) but it is
///   a CLOCK row judged on instructions too (its cycles per instruction x1.5 and
///   x0.67 by pass, x1.0 on the passes' mean), so they add NO extra pair (TLS-182,
///   owner decision q-20261203T074937-466ac1d2; until then this case pinned
///   the pair);
/// - the same, head's build counted partial (STUB_PARTIAL_CALL 1: running %
///   summed to 89, counts whole): FAIL on CPU, saying the row is not judged on
///   instructions and why; `partial` on the record and the warm row;
/// - head needs x1.5 cycles per instruction (STUB_CPI_HEAD), clock equal: no
///   CLOCK, a CPI label: FAIL on CPU;
/// - head's clock FASTER (x1.25, STUB_SLOW_HEAD 0.8) with x1.8 cycles per
///   instruction: a CLOCK label, but CPI never waives: FAIL on CPU, saying so;
/// - the lower clock with x1.1 instructions: FAIL on the instructions; with
///   x0.9: PASS (less work is no slowdown);
/// - a clean clock: head's build spends 0.5x its CPU in the kernel
///   (STUB_SYS_HEAD; user time, cycles and instructions unchanged): CPU x1.5,
///   no label: FAIL on CPU. This also pins the clock's divisor: user + system
///   seconds would read its clock x0.67, a CLOCK label, and a PASS;
/// - head's clock x0.67 (STUB_SLOW_HEAD 1.5) and its build 0.42 s longer in
///   wall only (STUB_BUILD_SLEEP_BY_PASS): wall x2.55, wall x clock x1.70,
///   instructions equal: the CPU is not judged, the wall (limit 1.6) is, as wall
///   x clock (TLS-217; until then this case was clock x0.56 with wall x1.8,
///   which wall x clock now reads x1.0: see
///   `speed_a_clock_rows_wall_is_judged_times_its_clock`): FAIL on wall only.
///
/// The kernel time is read into a 4 MiB buffer every stub server holds: a
/// buffer of head's own raised its peak memory x1.35 (a FAIL whatever the
/// CPU), and 64 KiB reads spent ~15 % in user time (a false CLOCK, x0.85).
///
/// Proofs (2026-11-28), each break alone, red, restored, green: the warm-up's
/// wall skipped on a row judged on instructions (`if not decided and w[...]`)
/// -> "a CLOCK row's wall was not judged" (red); every row taken as a CLOCK
/// row (`clock_judgment`'s label check off) -> "a clean clock stays a failure"
/// (red: the no-label kernel-time case passed on instructions). TLS-182
/// (2026-12-03): `warm_failures` without its `cpu_decided` skip -> "a CLOCK
/// row judged on instructions added the extra pair" (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_a_warm_clock_row_is_judged_on_instructions_and_keeps_its_wall() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        // Both PMUs counted: a `<not counted>` PMU is partial (TLS-130 r2).
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };
    let fails_on_cpu = |code: Option<i32>, text: &str| {
        code == Some(1)
            && text.contains("FAIL: build: CPU time x1.")
            && !text.contains("JUDGED ON INSTRUCTIONS")
    };

    let (dir, code, text) = run(&[("STUB_SLOW_HEAD", "1.5")]);
    assert_eq!(code, Some(0), "{text}");
    let v = speed_verdict(&text);
    assert!(
        v.starts_with("cdo-speed: PASS")
            && v.contains(" JUDGED ON INSTRUCTIONS (")
            && v.contains("owner decision q-20261128T044232-d365aaec")
            && v.contains("build: instructions x1.0000 (within x1.02) on a CLOCK x0.6")
            // The CPU ratio it did not judge (x1.49-x1.50, the passes' mean).
            && v.contains("): CPU x1.")
            // TLS-217: its wall x1.50 is judged as wall x clock, x1.00.
            && v.contains(" not judged; its wall x1.50 is, as wall x clock x1.00 (lost parallelism)"),
        "{text}"
    );
    // TLS-182 (owner decision q-20261203T074937-466ac1d2): warm-tests' CPU
    // passes disagree (the stub's positional factor, x2.25/x1.0), but the row
    // is judged on its instructions, so its CPU adds no extra pair.
    assert!(
        !text.contains("one more flipped") && !text.contains("warm-up 3"),
        "a CLOCK row judged on instructions added the extra pair: {text}"
    );
    let json = speed_json(dir.path());
    let build = json["warm_rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["call"] == "build")
        .unwrap()
        .clone();
    assert!(
        json["verdict"] == "PASS"
            && !json["clock_judged"].as_array().unwrap().is_empty()
            && json["clock_decision"] == "q-20261128T044232-d365aaec"
            && build["clock_judgment"]["judged"] == true
            && build["clock_judgment"]["ok"] == true,
        "{json}"
    );

    // A partial count: not judged on instructions, the CPU failure stands and
    // says why; speed.json's record and warm row carry `partial`.
    let (dir, code, text) = run(&[
        ("STUB_SLOW_HEAD", "1.5"),
        ("STUB_SECOND_FACTOR", "1.0"),
        ("STUB_PARTIAL_CALL", "1"),
    ]);
    let json = speed_json(dir.path());
    let partial_record = json["records"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["call"] == "build" && r["side"] == "head" && r["partial"].is_string());
    let partial_row = json["warm_rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["call"] == "build" && r["partial"].is_string());
    // Only the build's count is partial: warm-tests' is whole, and it is judged.
    assert!(
        code == Some(1)
            && !speed_verdict(&text).contains("build: instructions x")
            && text.lines().any(|l| l.contains("FAIL: build: CPU time x1.")
                && l.contains("(a CLOCK x0.6")
                && l.contains("not judged on instructions: a count may be partial: head build r"))
            && partial_record
            && partial_row,
        "a partial build count was judged on instructions (record {partial_record}, row \
         {partial_row}): {text}"
    );

    // More cycles per instruction (a stall regression's shape), clock equal.
    let (_dir, code, text) = run(&[("STUB_CPI_HEAD", "1.5"), ("STUB_SECOND_FACTOR", "1.0")]);
    assert!(
        fails_on_cpu(code, &text) && speed_verdict(&text).contains(" CPI: "),
        "a CPI excess was judged on instructions: {text}"
    );

    // A CLOCK label with a CPI excess: CPI never waives.
    let (_dir, code, text) = run(&[
        ("STUB_CPI_HEAD", "1.8"),
        ("STUB_SLOW_HEAD", "0.8"),
        ("STUB_SECOND_FACTOR", "1.0"),
    ]);
    assert!(
        fails_on_cpu(code, &text)
            && speed_verdict(&text).contains(" CLOCK: ")
            && text.lines().any(
                |l| l.contains("FAIL: build: CPU time x1.") && l.contains("(CPI never waives)")
            ),
        "a CLOCK row with a CPI excess was judged on instructions: {text}"
    );

    // More instructions fail; fewer pass.
    let (_dir, code, text) = run(&[
        ("STUB_SLOW_HEAD", "1.5"),
        ("STUB_INSTR_HEAD", "1.1"),
        ("STUB_SECOND_FACTOR", "1.0"),
    ]);
    assert!(
        code == Some(1)
            && text.contains("FAIL: build: instructions x1.1000 (over x1.02) on a CLOCK x0.6")
            && !text.contains("FAIL: build: CPU time"),
        "instructions x1.1 on a CLOCK row passed: {text}"
    );
    let (_dir, code, text) = run(&[
        ("STUB_SLOW_HEAD", "1.5"),
        ("STUB_INSTR_HEAD", "0.9"),
        ("STUB_SECOND_FACTOR", "1.0"),
    ]);
    assert!(
        code == Some(0) && text.contains("build: instructions x0.9000 (within x1.02) on a CLOCK"),
        "instructions x0.9 on a CLOCK row failed: {text}"
    );

    // No CLOCK label: the CPU limit judges as before.
    let (_dir, code, text) = run(&[("STUB_SYS_HEAD", "0.5")]);
    assert_eq!(code, Some(1), "a clean clock stays a failure: {text}");
    let v = speed_verdict(&text);
    assert!(
        // (TLS-172: no peak memory check here; under the stub clock both sides
        // declare the same peak, so it could no longer fail.)
        text.contains("FAIL: build: CPU time x1.")
            && !v.contains("JUDGED ON INSTRUCTIONS")
            && !v.contains(" CLOCK:"),
        "{text}"
    );

    // The warm-up's wall limit still judges a CLOCK row, as wall x clock
    // (TLS-217): head's build waits 0.42 s more (declared), wall x2.55 at clock
    // x0.67, so x1.70 lost to something other than the clock.
    let (_dir, code, text) = run(&[
        ("STUB_SLOW_HEAD", "1.5"),
        ("STUB_SECOND_FACTOR", "1.0"),
        ("STUB_BUILD_SLEEP_BY_PASS", "0:0.42"),
    ]);
    assert!(
        code == Some(1)
            && text.contains(
                "FAIL: build: wall time x2.55 (wall x clock x1.70, a CLOCK row) (limit 1.6"
            )
            && !text.contains("FAIL: build: CPU time")
            && text.contains("build: instructions x1.0000 (within x1.02) on a CLOCK"),
        "a CLOCK row's wall was not judged: {text}"
    );
}

/// ⟨TLS-182⟩ ENG-251's landing gate (2026-11-30 22:47), its build and warm-tests
/// per pass as the stub's knobs, from
/// `orchestrator-gate/target/cdo-gate-logs/20261130-224744-1910238/speed.log`
/// (the r0.1-r0.4 build and warm-tests lines: CPU seconds, instructions and
/// cycles per side): head's work (STUB_*_HEAD_BY_PASS) is the instruction
/// ratio, its cycles per instruction the CPI ratio, its slowness the rest of
/// the CPU ratio (the stub's clock is then 1/slow), and the build's declared
/// wall-only seconds (STUB_BUILD_SLEEP_BY_PASS, base 0.2 s a pass) give the
/// real wall ratio. Build CPU x1.395, x1.437, x0.998, x0.976 by pass, wall
/// x1.001, x1.096, x0.998, x0.972, instructions x1.0016, x0.9999, x0.9986,
/// x1.0025, CPI x0.995, x0.987, x0.993, x1.012; warm-tests CPU x0.979, x1.807,
/// x0.985, x1.009, instructions x1.0012, x1.0010, x1.0010, x1.0013, CPI x0.995,
/// x0.988, x0.986, x1.009 (its wall is its CPU here).
#[cfg(target_os = "linux")]
const ENG251_PASSES: [(&str, &str); 5] = [
    ("STUB_BUILD_HEAD_BY_PASS", "1.0016,0.9999,0.9986,1.0025"),
    (
        "STUB_BUILD_HEAD_PASS",
        "1.3994:0.995:0,1.4565:0.9865:0,1.0065:0.9929:0,0.9625:1.0119:0",
    ),
    (
        "STUB_BUILD_SLEEP_BY_PASS",
        "0.2:0.04289,0.2:0.08277,0.2:0.19989,0.2:0.19274",
    ),
    ("STUB_TESTS_HEAD_BY_PASS", "1.0012,1.001,1.001,1.0013"),
    (
        "STUB_TESTS_HEAD_PASS",
        "0.9828:0.995,1.8276:0.9879,0.9979:0.986,0.9986:1.0088",
    ),
];

/// ⟨TLS-182⟩ Owner decision q-20261203T074937-466ac1d2: a CLOCK row judged on
/// its instructions (`cpu_decided`) skips the CPU stability checks (the extra
/// flipped pair, HOST UNSTABLE) and keeps its wall there; a CLOCK row not judged
/// on instructions keeps its CPU checks. Warm-up cases, run in parallel (the
/// stub clock: CPU and wall are declared, so contention moves no ratio),
/// positional factor off, both PMUs counted:
/// 1. ENG-251's real numbers (`ENG251_PASSES`): the build (clock x0.70 on two
///    passes) and warm-tests (x0.75) are CLOCK rows judged on instructions, so
///    warm-tests' contradicted CPU (x0.979/x1.807) adds no pair: PASS, both rows
///    in `clock_judged`, two passes. The real gate added the pair and ended
///    HOST UNSTABLE on both rows' CPU.
/// 2. The same, head's warm-tests counted partial (STUB_PARTIAL_CALL 6): it is
///    not judged on instructions, so its CPU adds the pair and its passes 2 and
///    4 (x1.807/x1.009) end the run HOST UNSTABLE, exit 2; the build's CPU
///    (judged on instructions, x1.395/x0.998 and x1.437/x0.976 in its side
///    orders) is not in the HOST UNSTABLE line, but named "set aside" (r1,
///    Fable).
/// 3. ENG-268's real build (gate of 2026-12-03 07:18,
///    `orchestrator-gate/target/cdo-gate-logs/20261203-071813-4175182/speed.log`,
///    derived the same way, base's wall-only 0.2 s a pass): CPU x2.084, x1.255,
///    x1.269, x0.878, wall x1.850, x1.473, x1.711, x0.718, instructions x1.0004,
///    x0.9957, x0.9994, x1.0004, CPI x0.859, x0.921, x1.098, x0.958 (warm-tests
///    neutral here: it failed nothing in that run). Judged on instructions, and
///    its wall (x1.65 on two passes, over 1.6, contradicted x1.256) is judged
///    as wall x clock (TLS-217, owner decision q-20261203T082138-314489c4):
///    x0.763 and x1.076 at clock x0.413 and x0.730, x0.91: no pair, PASS, the
///    verdict naming both walls. Under TLS-182 alone this case ended HOST
///    UNSTABLE on its raw wall passes 2 and 4 (x1.473/x0.718), as that landing
///    did.
/// 4. Instructions x1.1 on a CLOCK row with contradicted CPU (x1.2/x1.8): FAIL
///    on the instructions, no pair (this pins the existing verdict; no proof of
///    this change).
/// 5. Judged on instructions after pass 2, not after pass 4: the build at clock
///    x0.67 and CPU x1.5 in passes 1 and 2, then x1.5 cycles per instruction and
///    CPU x2.5 (the four-pass CPI x1.22 is beyond the band); warm-tests'
///    contradicted real work (x1.0/x2.4) adds the pair. The build's CPU failure
///    after pass 4 is checked too: HOST UNSTABLE on its passes 1 and 3.
/// 6. (`speed_a_rounds_row_judged_on_instructions_adds_no_round`.)
/// 7. Not judged on instructions after pass 2, judged after pass 4: the build's
///    clock x0.8, x1.2 (no CLOCK label on two passes) with kernel time making
///    its CPU x1.75, x1.03 (a contradicted failure: the pair), then clock x0.7
///    twice (CLOCK x0.83 on four passes), instructions x1.001: PASS judged on
///    instructions, the same-order check leaving out its CPU and the verdict
///    saying so: its passes 2 and 4 (x1.033/x1.429) "set aside: judged on
///    instructions", also in speed.json's `host_unstable_set_aside`.
/// 8. Cycles per instruction x1.2 and x0.83 by pass (x1.0 on the passes' mean),
///    clock x0.67: judged on instructions under the warm-up's rule (the mean),
///    so its contradicted CPU (x1.8/x1.25) adds no pair: PASS. Under the
///    rounds' rule (per pair) x1.2 is beyond the band: what a judgment stored
///    in `judge` (before `judge_warm` sets `warm`) would read.
/// 9. Judged on instructions after pass 2, judged on CPU after pass 4, its CPU
///    under the limit then (r1, Fable): the build at clock x0.67 and CPU x1.5 in
///    passes 1 and 2 (a CPU failure the pair does not see), then clock x1.2 and
///    CPU x0.83 (four-pass clock x0.894, no CLOCK label; CPU x1.118, passing);
///    warm-tests' contradicted work (x1.0/x2.4) adds the pair. The build's raw
///    CPU failure after pass 2 is still checked in side order: HOST UNSTABLE on
///    its passes 1 and 3 (x1.500/x0.833).
///
/// Proofs (2026-12-03), each break alone by Edit, red, restored, green. On the
/// first version (a same-order list of the skipped pass-2 failures plus the
/// pass-4 ones): `warm_failures` without the `cpu_decided` skip -> 1 adds the
/// pair and PASSes on 4 passes (the same-order check still leaves the CPU out),
/// and 2 and 3 (the build's CPU, x2.084/x1.255 in 3, becomes a trigger beside
/// its wall, and is named), 4 and 8 add it too (red); the skip on any CLOCK
/// label instead of `cpu_decided` -> 2 adds no pair, and 5 (red); the skip on
/// the wall too -> 3 adds no pair, "FAIL: build: wall time x1.65 (limit 1.6,
/// warm-up, 2 pass(es)...", exit 1 (red); `cpu_decided` asked with `warm` unset -> 8 adds the pair and
/// FAILs on CPU x1.50, and 3 (ENG-268's per-pass CPI x0.859) (red). The stub's
/// STUB_BUILD_HEAD_BY_PASS not wrapping (before this task) -> 3's verdict
/// carries "IR ROWS NOT RUN (SystemExit: cdo-speed: head-ir-fill: the MCP
/// server closed its stdout)": the IR rows' builds after four passes ran past
/// the list (red). On the final version (r1, Fable: the RAW pass-2 failures,
/// less the CPU of the rows judged on instructions after pass 4; the pass-4
/// list dropped: with a raw pass-2 list it was green under every case, and it
/// alone would have turned a non-CLOCK row's first failure after pass 4 from
/// FAIL into HOST UNSTABLE, which no decision asked for): the list from the
/// skipped `fails2` -> 9 FAILs on warm-tests, exit 1, not HOST UNSTABLE, and 5
/// (red); `set_aside` left empty -> 2, 3 and 7 lose their "set aside" text
/// (red); the CPU of the rows judged on instructions after pass 4 not taken
/// out -> 2, 3 and 7 HOST UNSTABLE on the build's CPU too ("build cpu passes 1
/// and 3 x1.395/x0.998", ENG-251's real shape; "x2.084/x1.269", ENG-268's;
/// "passes 2 and 4 x1.033/x1.429") (red). These ran on TLS-182's code, where 3
/// still ended HOST UNSTABLE on its raw wall; TLS-217 judges that wall as wall x
/// clock (its proofs: `speed_a_clock_rows_wall_is_judged_times_its_clock`).
#[cfg(target_os = "linux")]
#[test]
fn speed_a_clock_row_judged_on_instructions_adds_no_pair() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_SECOND_FACTOR", "1.0"),
            // Both PMUs counted: a `<not counted>` PMU is partial (TLS-130 r2).
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };
    let mut eng251_partial = ENG251_PASSES.to_vec();
    eng251_partial.push(("STUB_PARTIAL_CALL", "6"));
    let cases: [&[(&str, &str)]; 8] = [
        &ENG251_PASSES,
        &eng251_partial,
        &[
            ("STUB_BUILD_HEAD_BY_PASS", "1.0004,0.9957,0.9994,1.0004"),
            (
                "STUB_BUILD_HEAD_PASS",
                "2.4242:0.8593:0,1.3692:0.9205:0,1.1559:1.0982:0,0.9163:0.9576:0",
            ),
            (
                "STUB_BUILD_SLEEP_BY_PASS",
                "0.2:0.27618,0.2:0.38162,0.2:0.51918,0.2:0.07963",
            ),
        ],
        &[
            ("STUB_BUILD_HEAD_PASS", "1.2:1:0,1.8:1:0"),
            ("STUB_INSTR_HEAD", "1.1"),
            ("STUB_SLEEP_S", "2"),
        ],
        &[
            (
                "STUB_BUILD_HEAD_PASS",
                "1.5:1:0,1.5:1:0,1.6667:1.5:0,1.6667:1.5:0",
            ),
            ("STUB_TESTS_HEAD_BY_PASS", "1.0,2.4,1.0,2.4"),
            ("STUB_SLEEP_S", "2"),
        ],
        &[
            (
                "STUB_BUILD_HEAD_PASS",
                "1.25:1:0.5,0.8333:1:0.2,1.4286:1:0,1.4286:1:0",
            ),
            ("STUB_INSTR_HEAD", "1.001"),
        ],
        &[
            ("STUB_BUILD_HEAD_PASS", "1.5:1.2:0,1.5:0.8333:0"),
            ("STUB_SLEEP_S", "2"),
        ],
        &[
            (
                "STUB_BUILD_HEAD_PASS",
                "1.5:1:0,1.5:1:0,0.8333:1:0,0.8333:1:0",
            ),
            ("STUB_TESTS_HEAD_BY_PASS", "1.0,2.4,1.0,2.4"),
            ("STUB_SLEEP_S", "2"),
        ],
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .map(|&extra| s.spawn(move || run(extra)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let judged = |dir: &tempfile::TempDir, call: &str| {
        speed_json(dir.path())["warm_rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["call"] == call && r["clock_judgment"]["judged"] == true)
    };
    let no_pair = |text: &str| !text.contains("one more flipped") && !text.contains("warm-up 3");
    // Every case is checked before the test fails, so a break shows each one.
    let mut wrong = Vec::new();

    let (dir, code, text) = &results[0];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.starts_with("cdo-speed: PASS")
        && no_pair(text)
        && v.contains("build: instructions x1.00")
        // TLS-217: its wall x1.05 at clock x0.70, both named.
        && v.contains(" not judged; its wall x1.05 is, as wall x clock x0.73 (lost parallelism)")
        && v.contains("warm-tests: instructions x1.0011 (within x1.02) on a CLOCK x0.7")
        && judged(dir, "build")
        && judged(dir, "warm-tests")
        && speed_json(dir.path())["warm_samples"] == 2)
    {
        wrong.push(format!(
            "1 ENG-251: not a PASS on instructions without the pair: {text}"
        ));
    }

    let (_dir, code, text) = &results[1];
    let v = speed_verdict(text);
    if !(*code == Some(2)
        && v.starts_with("cdo-speed: HOST UNSTABLE")
        && v.contains("contradicted beyond x1.25: warm-tests cpu x0.979/x1.807;")
        && v.contains(
            "still disagree: warm-tests cpu passes 2 and 4 x1.807/x1.009; build cpu passes 1 and \
             3 x1.395/x0.998; build cpu passes 2 and 4 x1.437/x0.976 set aside: judged on \
             instructions)"
        )
        // The build's CPU is said, but does not make the run unstable.
        && text.contains(
            "FAIL: HOST UNSTABLE: the same-order warm-up passes still disagree beyond x1.25: \
             warm-tests cpu passes 2 and 4 x1.807/x1.009 (cannot run, exit 2)"
        )
        // Four passes, then the IR rows' builds: the stub's per-pass list wraps.
        && !v.contains("IR ROWS NOT RUN"))
    {
        wrong.push(format!(
            "2 partial warm-tests: its CPU did not keep the pair and the same-order check (or the \
             IR rows did not run): {text}"
        ));
    }

    let (dir, code, text) = &results[2];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.starts_with("cdo-speed: PASS")
        && no_pair(text)
        && v.contains("CPU x1.6")
        && v.contains(" not judged; its wall x1.65 is, as wall x clock x0.91 (lost parallelism)")
        && judged(dir, "build"))
    {
        wrong.push(format!(
            "3 ENG-268: the wall of a CLOCK row was not judged as wall x clock: {text}"
        ));
    }

    let (_dir, code, text) = &results[3];
    if !(*code == Some(1)
        && text.contains("FAIL: build: instructions x1.1000 (over x1.02) on a CLOCK x0.6")
        && !text.contains("FAIL: build: CPU time")
        && no_pair(text))
    {
        wrong.push(format!(
            "4 instructions x1.1 on a CLOCK row: not a FAIL on them: {text}"
        ));
    }

    let (_dir, code, text) = &results[4];
    let v = speed_verdict(text);
    if !(*code == Some(2)
        && v.contains("contradicted beyond x1.25: warm-tests cpu x1.000/x2.400;")
        && v.contains("build cpu passes 1 and 3 x1.500/x2.500"))
    {
        wrong.push(format!(
            "5 judged after pass 2 only: its CPU failure after pass 4 was not checked: {text}"
        ));
    }

    let (dir, code, text) = &results[5];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.starts_with("cdo-speed: PASS")
        && v.contains("contradicted beyond x1.25: build cpu x1.750/x1.033;")
        // Said, never hidden: the CPU disagreement it set aside.
        && v.contains(
            "the same-order passes agree on what is still judged, judged on 4 passes; \
             build cpu passes 2 and 4 x1.033/x1.429 set aside: judged on instructions)"
        )
        && speed_json(dir.path())["host_unstable_set_aside"]
            == serde_json::json!(["build cpu passes 2 and 4 x1.033/x1.429"])
        && judged(dir, "build"))
    {
        wrong.push(format!(
            "7 judged after pass 4 only: its CPU counted toward HOST UNSTABLE, or its set-aside \
             CPU was not said: {text}"
        ));
    }

    let (dir, code, text) = &results[6];
    if !(*code == Some(0)
        && speed_verdict(text).starts_with("cdo-speed: PASS")
        && no_pair(text)
        && judged(dir, "build"))
    {
        wrong.push(format!(
            "8 CPI x1.2/x0.83 by pass: judged by the rounds' rule, not the passes' mean: {text}"
        ));
    }

    let (_dir, code, text) = &results[7];
    let v = speed_verdict(text);
    if !(*code == Some(2)
        && v.starts_with("cdo-speed: HOST UNSTABLE")
        && v.contains("contradicted beyond x1.25: warm-tests cpu x1.000/x2.400;")
        && text.contains(
            "FAIL: HOST UNSTABLE: the same-order warm-up passes still disagree beyond x1.25: \
             build cpu passes 1 and 3 x1.500/x0.833",
        ))
    {
        wrong.push(format!(
            "9 judged on instructions after pass 2 only, CPU passing after pass 4: its CPU \
             skipped the same-order check: {text}"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ⟨TLS-217⟩ Owner decision q-20261203T082138-314489c4: the warm-up wall of a
/// CLOCK row judged on instructions is judged (limit, extra pair, same-order
/// check) as wall x the sides' clock ratio; the verdict names both. The clock is
/// cycles per second per thread, so lost parallelism still shows. Cases, in
/// parallel, positional factor off, both PMUs counted (the stub clock: wall is
/// the declared CPU plus declared wall-only seconds):
/// - clock only: head's clock x0.56 (STUB_SLOW_HEAD 1.8), CPU and wall x1.8,
///   instructions equal: wall x clock x1.00: PASS, naming both walls (until
///   TLS-217 a FAIL on wall);
/// - lost parallelism at the same clock: head's build 0.28 s longer in wall only
///   (STUB_BUILD_SLEEP_BY_PASS 0:0.28): wall x1.70, no CLOCK label: FAIL on
///   wall, as before (the CLOCK-row shape, wall x2.55 at clock x0.67, wall x
///   clock x1.70, FAILs in
///   `speed_a_warm_clock_row_is_judged_on_instructions_and_keeps_its_wall`);
/// - judged on instructions after pass 4, not after pass 2: the build's clock
///   x0.8, x1.2 (no CLOCK label on two passes), then x0.7 twice; its raw wall
///   x2.0, x1.3 (x1.61 on two passes, contradicted: the pair), then x2.4, x2.0;
///   wall x clock x1.60, x1.56, x1.68, x1.40. The same-order check takes the
///   failures after pass 2 on the measures the final judgment judges (`judged_as`:
///   its wall x clock, x1.58 on two passes, did not fail), so its raw wall
///   failure does not end the run: PASS on four passes (wall x clock x1.56), the
///   raw wall's disagreement (passes 2 and 4, x1.300/x2.000) set aside and said;
/// - wall x clock's extra pair and stability check (r1, Fable): the build at
///   clock x0.67 in every pass, its raw wall x3.3, x1.95, x1.8, x1.95 (declared
///   wall-only seconds), so wall x clock x2.2, x1.3, x1.2, x1.3: after pass 2
///   x1.69, over 1.6 and contradicted, so the pair named "wall x clock"; four
///   passes x1.45 would pass, but passes 1 and 3 disagree (x2.200/x1.200): HOST
///   UNSTABLE naming "build wall x clock", its raw wall's disagreement set aside.
///
/// The real runs: ENG-268's build and ENG-251's (case 3 and 1 of
/// `speed_a_clock_row_judged_on_instructions_adds_no_pair`).
///
/// Proofs (2026-12-03), each break alone by Edit, red, restored, green: the raw
/// wall judged on a row judged on instructions (`judged_as` giving "wall", the
/// verdict's `judged_wall` the raw wall) -> "clock only: its wall was not
/// judged as wall x clock", the third case HOST UNSTABLE on "build wall passes
/// 2 and 4 x1.300/x2.000", and ENG-268 (case 3 of
/// `speed_a_clock_row_judged_on_instructions_adds_no_pair`) HOST UNSTABLE on
/// "build wall passes 2 and 4 x1.473/x0.718", as its landing was (red); the
/// wall not judged on such a row (`judged_as` empty, `judged_wall` 0) -> "a
/// CLOCK row's wall was not judged" in
/// `speed_a_warm_clock_row_is_judged_on_instructions_and_keeps_its_wall`, the
/// wall x2.55 at clock x0.67 passing (red); the same-order check keeping the raw
/// wall of a row judged on instructions after pass 4 -> the third case "HOST
/// UNSTABLE: ... build wall passes 2 and 4 x1.300/x2.000" (red). (r1, Fable)
/// The same-order check without `clock_wall` -> "wall x clock: no pair, or no
/// stability check, on a contradicted failure": a plain PASS on the four-pass
/// x1.45 (red). (The third case is now the fourth.)
#[cfg(target_os = "linux")]
#[test]
fn speed_a_clock_rows_wall_is_judged_times_its_clock() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_SECOND_FACTOR", "1.0"),
            // Both PMUs counted: a `<not counted>` PMU is partial (TLS-130 r2).
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };
    let cases: [&[(&str, &str)]; 4] = [
        &[("STUB_SLOW_HEAD", "1.8")],
        &[("STUB_BUILD_SLEEP_BY_PASS", "0:0.28")],
        &[
            ("STUB_BUILD_HEAD_PASS", "1.5:1:0"),
            ("STUB_BUILD_SLEEP_BY_PASS", "0:0.72,0:0.18,0:0.12,0:0.18"),
        ],
        &[
            (
                "STUB_BUILD_HEAD_PASS",
                "1.25:1:0,0.8333:1:0,1.4286:1:0,1.4286:1:0",
            ),
            (
                "STUB_BUILD_SLEEP_BY_PASS",
                "0:0.3,0:0.18668,0:0.38856,0:0.22856",
            ),
        ],
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .map(|&extra| s.spawn(move || run(extra)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let mut wrong = Vec::new();

    let (_dir, code, text) = &results[0];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.starts_with("cdo-speed: PASS")
        && v.contains(" not judged; its wall x1.80 is, as wall x clock x1.00 (lost parallelism)")
        && !text.contains("FAIL: build: wall"))
    {
        wrong.push(format!(
            "clock only: its wall was not judged as wall x clock: {text}"
        ));
    }

    let (_dir, code, text) = &results[1];
    if !(*code == Some(1)
        && text.contains(
            "FAIL: build: wall time x1.70 (limit 1.6, warm-up, 2 pass(es); lost parallelism?)",
        )
        && !speed_verdict(text).contains(" CLOCK:"))
    {
        wrong.push(format!("lost parallelism at the same clock passed: {text}"));
    }

    let (_dir, code, text) = &results[2];
    let v = speed_verdict(text);
    if !(*code == Some(2)
        && v.starts_with("cdo-speed: HOST UNSTABLE")
        && v.contains("contradicted beyond x1.25: build wall x clock x2.200/x1.300;")
        && v.contains(
            "still disagree: build wall x clock passes 1 and 3 x2.200/x1.200; build wall passes \
             1 and 3 x3.300/x1.800 set aside: judged on instructions and wall x clock)",
        )
        && text.contains(
            "FAIL: HOST UNSTABLE: the same-order warm-up passes still disagree beyond x1.25: \
             build wall x clock passes 1 and 3 x2.200/x1.200 (cannot run, exit 2)",
        ))
    {
        wrong.push(format!(
            "wall x clock: no pair, or no stability check, on a contradicted failure: {text}"
        ));
    }

    let (dir, code, text) = &results[3];
    let v = speed_verdict(text);
    let build_judged = speed_json(dir.path())["warm_rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["call"] == "build" && r["clock_judgment"]["judged"] == true);
    if !(*code == Some(0)
        && v.starts_with("cdo-speed: PASS")
        && v.contains("contradicted beyond x1.25: build wall x2.000/x1.300;")
        && v.contains(
            "the same-order passes agree on what is still judged, judged on 4 passes; build wall \
             passes 2 and 4 x1.300/x2.000 set aside: judged on instructions and wall x clock)",
        )
        && v.contains("its wall x1.88 is, as wall x clock x1.56")
        && build_judged)
    {
        wrong.push(format!(
            "judged after pass 4 only: its raw wall decided HOST UNSTABLE, or was not said: {text}"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ⟨TLS-182⟩ The rounds: a round total judged on its instructions adds no round
/// for CPU and wall ratios that straddle their limits, and says no "(rounds
/// disagree: the median decides)": the verdict judges neither. Every round call
/// burns 0.4 s (the round total, 2.4 s a side, is judged); two rounds, at most
/// three; head's clock x0.91 then x0.74 (STUB_ROUND_HEAD 1.1:1, 1.35:1; CPU and
/// wall x1.1 and x1.35, across 1.2 and 1.3), cycles per instruction equal:
/// - whole counts: a CLOCK row (x0.83 on the median) judged on instructions:
///   PASS after two rounds;
/// - head's 9th call (a round call) counted partial (STUB_PARTIAL_CALL 9): not
///   judged on instructions, so the rounds disagree and a third round runs;
/// - (TLS-219 review r1, sol) since TLS-219 the straddle test reads CPU and
///   wall x clock, which the first case keeps at about x1.0: head x1.35 slower
///   in every round (clock x0.74) and its round calls waiting 0.3 s more in
///   round 2 only (STUB_ROUND_HEAD_SLEEP 0,0.3): wall x clock x1.0 then x1.56,
///   across 1.3, CPU x clock x1.0: a CLOCK row judged on instructions, PASS
///   after two rounds.
///
/// Proof (2026-12-03): `judge`'s straddle test without `not cpu_decided(row)`
/// -> "a round total judged on instructions added a round" (round 3 ran)
/// (red); restored, green. Redone on TLS-219 (review r1): the same break ->
/// the third case alone red (round 3 ran); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_a_rounds_row_judged_on_instructions_adds_no_round() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_ROUND_BURN_S", "0.4"),
            ("STUB_ROUND_HEAD", "1.1:1,1.35:1,1.35:1"),
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        speed_with_stub(
            dir.path(),
            "1.0",
            &["--rounds", "2", "--max-rounds", "3"],
            &env,
        )
    };
    let cases: [&[(&str, &str)]; 3] = [
        &[],
        &[("STUB_PARTIAL_CALL", "9")],
        &[
            ("STUB_ROUND_HEAD", "1.35:1,1.35:1,1.35:1"),
            ("STUB_ROUND_HEAD_SLEEP", "0,0.3,0.3"),
        ],
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .map(|&extra| s.spawn(move || run(extra)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let (code, text) = &results[0];
    assert!(
        *code == Some(0)
            && speed_verdict(text)
                .contains("round-total: instructions x1.0000 (within x1.02) on a CLOCK x0.8")
            && !text.contains("round 3:")
            && !text.contains("one more round")
            && !text.contains("(rounds disagree"),
        "a round total judged on instructions added a round: {text}"
    );
    let (code, text) = &results[1];
    assert!(
        *code == Some(1)
            && text.contains("the rounds disagree about round-total: one more round")
            && text.contains("round 3:")
            && text.contains("(rounds disagree: the median decides)"),
        "a round total not judged on instructions lost its extra round: {text}"
    );
    let (code, text) = &results[2];
    assert!(
        *code == Some(0)
            && speed_verdict(text)
                .contains("round-total: instructions x1.0000 (within x1.02) on a CLOCK x0.7")
            && !text.contains("round 3:")
            && !text.contains("one more round")
            && !text.contains("(rounds disagree"),
        "a round total judged on instructions added a round for its wall x clock: {text}"
    );
}

/// ⟨TLS-219⟩ Owner decision q-20261203T144905-caa90f45: a rounds row whose counts
/// can be trusted (`counts_untrusted`: whole, covered, cycles per instruction
/// within the band on every pair) has its CPU judged as CPU x the pair's clock
/// ratio (the user-cycles ratio), then the median; the verdict names both. Every
/// round call burns 0.4 s (the round total, 2.4 s a side, is judged; the calls
/// alone are not); head's factors per round in STUB_ROUND_HEAD (slow:cpi: CPU
/// x slow x cpi, clock x1/slow, cycles per instruction x cpi). Cases, in
/// parallel:
/// 1. The real round total of TLS-217's sanity run (master 587812b2e against
///    itself, 2026-12-03, /work/.al-sem/tools-notes/tls217/sanity-20261203/
///    speed.json): CPU x1.289, x1.220, x0.711, x0.863, x1.722 at clock x0.827,
///    x0.890, x1.381, x1.116, x0.629 (the median x0.890: no CLOCK label), five
///    rounds. The real gate FAILed it on CPU x1.22; CPU x clock x1.066, x1.086,
///    x0.982, x0.964, x1.083, median x1.07: PASS, said.
/// 2. Lost work: instructions, cycles and CPU x1.3 more at clock x0.9: CPU x1.44,
///    CPU x clock x1.30: FAIL on CPU x clock, both named.
/// 3. A cycles-per-instruction regression at the same clock (CPU x1.3, CPI
///    x1.3, beyond the band): its counts are not trusted, so the raw CPU: FAIL,
///    saying why.
/// 4. Case 1 with a partial count (head's 9th call): the raw CPU x1.22: FAIL,
///    saying why.
/// 5. The extra round: CPU x1.154 and x1.288 at clock x0.971 and x0.870 (the
///    median x0.92: no CLOCK label), cycles per instruction x1.12 in both (CPU
///    x clock x1.12): the raw CPU is across 1.2 (median x1.22, a FAIL), the wall
///    under 1.3 either way: no extra round (two rounds, at most three), PASS.
/// 6. The wall (owner decision q-20261203T153653-d19d5502): CPU and wall x1.31
///    at clock x0.870 with cycles per instruction x1.14, both inside the bands:
///    the raw wall (and CPU) over the limit, wall x clock and CPU x clock x1.14:
///    PASS, both said (two measures of one row).
/// 7. (TLS-219 review r1, Fable) A wall-only wait (a lock wait) on a trusted
///    row: head's round calls wait 0.16 s more (STUB_ROUND_HEAD_SLEEP), clock
///    and CPU x1.00: wall x clock x1.40: FAIL on it, both named.
///
/// Proofs (2026-12-03), each break alone by Edit, red, restored, green:
/// (review r1) the wall limit dropped for a trusted row (`rc["ratio"] > lim`
/// only for the CPU) -> 7 PASSes (red);
/// `round_cpu` always the raw one (CPU and wall) -> 1 FAILs on CPU x1.22, 2 not
/// on CPU x clock, 5 runs a third round, 6 FAILs (red); the rounds' raw wall
/// kept (`round_cpu` normalising the CPU only) -> 6 alone, "FAIL: round-total:
/// wall time x1.31 (limit 1.3)" (red); `round_cpu` ignoring the trust rule -> 4
/// PASSes on CPU x clock x1.07 with a partial count, 3 reads "CPU x clock x1.30"
/// (red); the straddle test on the raw CPU -> 5 runs a third round (red); CPU
/// and wall divided by the clock in place of times -> 1, 2, 5 and 6 (red).
#[cfg(target_os = "linux")]
#[test]
fn speed_a_rounds_cpu_is_judged_times_its_clock() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |rounds: &'static [&'static str], extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_ROUND_BURN_S", "0.4"),
            // Both PMUs counted: a `<not counted>` PMU is partial (TLS-130 r2).
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        speed_with_stub(dir.path(), "1.0", rounds, &env)
    };
    const FIVE: &[&str] = &["--rounds", "5", "--max-rounds", "5"];
    const TWO: &[&str] = &["--rounds", "2", "--max-rounds", "3"];
    const SANITY: &str = "1.2099:1.0656,1.1233:1.0861,0.7244:0.9820,0.8960:0.9637,1.5898:1.0834";
    // (the extra arguments, the stub's environment)
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);
    let cases: [Case; 7] = [
        (FIVE, &[("STUB_ROUND_HEAD", SANITY)]),
        (
            TWO,
            &[
                ("STUB_ROUND_HEAD", "1.1111:1.3,1.1111:1.3,1.1111:1.3"),
                ("STUB_INSTR_HEAD", "1.3"),
            ],
        ),
        (TWO, &[("STUB_ROUND_HEAD", "1:1.3,1:1.3,1:1.3")]),
        (
            FIVE,
            &[("STUB_ROUND_HEAD", SANITY), ("STUB_PARTIAL_CALL", "9")],
        ),
        (TWO, &[("STUB_ROUND_HEAD", "1.03:1.12,1.15:1.12,1.15:1.12")]),
        (
            TWO,
            &[("STUB_ROUND_HEAD", "1.149:1.14,1.149:1.14,1.149:1.14")],
        ),
        (
            TWO,
            &[
                ("STUB_ROUND_HEAD", "1:1,1:1,1:1"),
                ("STUB_ROUND_HEAD_SLEEP", "0.16,0.16,0.16"),
            ],
        ),
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .map(|&(rounds, extra)| s.spawn(move || run(rounds, extra)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let mut wrong = Vec::new();

    let (code, text) = &results[0];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.starts_with("cdo-speed: PASS")
        && v.contains(
            " JUDGED X CLOCK (1 measure(s), owner decisions q-20261203T144905-caa90f45 and \
             q-20261203T153653-d19d5502): round-total: CPU x1.22 judged as CPU x clock x1.07",
        )
        && !text.contains("FAIL: round-total"))
    {
        wrong.push(format!(
            "1 the sanity run's rounds: not a PASS on CPU x clock: {text}"
        ));
    }

    let (code, text) = &results[1];
    if !(*code == Some(1)
        && text.contains("FAIL: round-total: CPU x clock x1.30 (CPU time x1.44; limit 1.2)"))
    {
        wrong.push(format!(
            "2 lost work x1.3: not a FAIL on CPU x clock: {text}"
        ));
    }

    let (code, text) = &results[2];
    if !(*code == Some(1)
        && text.lines().any(|l| {
            l.contains(
                "FAIL: round-total: CPU time x1.30 (limit 1.2) (not CPU x clock: cycles \
                        per instruction x1.300",
            )
        }))
    {
        wrong.push(format!(
            "3 cycles per instruction x1.3: not a FAIL on the raw CPU, saying why: {text}"
        ));
    }

    let (code, text) = &results[3];
    if !(*code == Some(1)
        && text.lines().any(|l| {
            l.contains(
                "FAIL: round-total: CPU time x1.22 (limit 1.2) (not CPU x clock: a count \
                        may be partial: head round-total r",
            )
        }))
    {
        wrong.push(format!(
            "4 a partial count: not the raw CPU, saying why: {text}"
        ));
    }

    let (code, text) = &results[4];
    let extra_round = text.contains("one more round") || text.contains("round 3:");
    if extra_round
        || *code != Some(0)
        || !speed_verdict(text).contains("round-total: CPU x1.22 judged as CPU x clock x1.12")
    {
        wrong.push(format!(
            "5 CPU across the limit but CPU x clock steady: an extra round, or not a PASS: {text}"
        ));
    }

    let (code, text) = &results[5];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.contains(" JUDGED X CLOCK (2 measure(s), ")
        && v.contains("round-total: CPU x1.31 judged as CPU x clock x1.14")
        && v.contains("round-total: wall x1.31 judged as wall x clock x1.14")
        && !text.contains("FAIL: round-total"))
    {
        wrong.push(format!(
            "6 wall x1.31 at clock x0.87: not judged as wall x clock: {text}"
        ));
    }

    let (code, text) = &results[6];
    if !(*code == Some(1)
        && text.contains("FAIL: round-total: wall x clock x1.40 (wall time x1.40; limit 1.3)"))
    {
        wrong.push(format!(
            "7 a wall-only wait on a trusted row: not a FAIL on wall x clock: {text}"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ⟨TLS-111 review r2, sol; TLS-168⟩ A CLOCK row is judged on instructions only
/// with counts that cover the call on both sides in every pass. Each case has
/// head's clock lower with equal instructions and cycles (STUB_SLOW_HEAD 1.5),
/// and:
/// - head's build uncounted in pass 1 only (STUB_INSTR_ZERO_BUILD_PASS 0): the
///   build row has no instruction ratio and so no clock: its CPU failure stays
///   a failure;
/// - the counters ran for 0.6 of each call's CPU seconds (STUB_PERF_COVER):
///   each burning call's record keeps its counts but reads `covered: false`,
///   with no instruction count (TLS-130) and no clock, so no build ratio, no
///   label and no judgment on instructions: FAIL.
///
/// The positional factor is off (STUB_SECOND_FACTOR 1) in the last, so no
/// extra pair runs; in the first none runs either (its warm-tests' CPU is
/// contradicted, but warm-tests is a CLOCK row judged on instructions: TLS-182). The
/// warm-up's wall limit on a CLOCK row (this test's old CPU-and-wall case) is
/// pinned in `speed_a_warm_clock_row_is_judged_on_instructions_and_keeps_its_wall`.
///
/// Mutations (2026-11-21, round 3): `covers` always true -> the partly covered
/// run PASSes, exit 0 (red); `judge` taking the clock, CPI and instruction
/// ratios from the passes that were counted (`any` pass, not `all`) -> the
/// build is made advisory from pass 2 alone and the run PASSes, exit 0 (red).
/// Each restored, green. TLS-130 (2026-11-25): `timed_call` keeping an
/// uncovered count's `instr` -> "uncovered counts kept for diagnostics, with no
/// instruction count or clock" (red). Restored, green. (Under TLS-111's
/// advisory then; the guards are `judge`'s and `timed_call`'s, unchanged.)
#[cfg(target_os = "linux")]
#[test]
fn speed_a_clock_row_needs_covering_counts() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        // Both PMUs counted, so only the guard under test withholds (TLS-130 r2).
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };
    // The build's CPU failure is a FAIL line, and it was not judged on
    // instructions (the verdict line lists the rows that were).
    let no_build_advisory = |text: &str| {
        text.contains("FAIL: build: CPU time x1.")
            && !speed_verdict(text).contains("build: instructions x")
    };

    // One side uncounted in one pass.
    let (_dir, code, text) = run(&[
        ("STUB_SLOW_HEAD", "1.5"),
        ("STUB_INSTR_ZERO_BUILD_PASS", "0"),
    ]);
    assert_eq!(code, Some(1), "{text}");
    assert!(no_build_advisory(&text), "{text}");

    // Counters that cover only part of each call.
    let (dir, code, text) = run(&[
        ("STUB_SLOW_HEAD", "1.5"),
        ("STUB_SECOND_FACTOR", "1.0"),
        ("STUB_PERF_COVER", "0.6"),
    ]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("FAIL: build: CPU time x1.") && !text.contains("JUDGED ON INSTRUCTIONS"),
        "{text}"
    );
    let json = speed_json(dir.path());
    let builds: Vec<_> = json["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["call"] == "build")
        .collect();
    assert!(
        !builds.is_empty()
            && builds.iter().all(|r| r["covered"] == false
                && r["counts"]["cpu_core/instructions/u"]
                    .as_f64()
                    .is_some_and(|i| i > 0.0)
                && r["instr"].is_null()
                && r["clock"].is_null()),
        "uncovered counts kept for diagnostics, with no instruction count or clock: {builds:?}"
    );
    // TLS-130: so no instruction ratio either (a multiplexed perf group loses
    // the same time on both its events; only coverage shows it).
    assert!(
        !speed_verdict(&text).contains("build x"),
        "an uncovered count reached an instruction ratio: {text}"
    );
}

/// ⟨TLS-168⟩ Owner decision q-20261128T044232-d365aaec, on the rounds (the
/// decision's own case: batch 5 failed prove and the round total on CPU and
/// wall at clock x0.70, instructions x0.998): a CLOCK row is judged on its
/// instructions alone, its CPU and wall limits not deciding it. Every round
/// call burns 0.4 s (STUB_ROUND_BURN_S), so the round total (2.4 s a side, over
/// MIN_SECONDS 2) is judged; three rounds; head's factors per round in
/// STUB_ROUND_HEAD (slow:cpi). The runs go in parallel (each its own folder,
/// slot and stub servers; the stub clock makes wall its CPU, so contention
/// moves no ratio).
/// - all three at a lower clock (1.35:1): CPU and wall x1.35, over both limits,
///   instructions equal: PASS, the round total listed as judged on
///   instructions with the CPU and wall it did not judge;
/// - the same with head's instructions x1.03 (STUB_INSTR_HEAD): FAIL on the
///   instructions (x1.03 over x1.02);
/// - no CLOCK label (1:1.35: x1.35 cycles per instruction, clock equal): FAIL
///   on CPU and wall, as before;
/// - the lower clock, but head's 9th call (a round call) counted partial
///   (STUB_PARTIAL_CALL: its running % summed to 89, counts whole): FAIL on CPU
///   and wall, each saying the row is not judged on instructions and why; the
///   call's record carries `partial` and the round-total row the reason joined
///   from it (head's round-total record is judged in memory, not written);
/// - round 1 at more cycles per instruction (1:1.25), rounds 2 and 3 at a lower
///   clock: the row's medians read a CLOCK label (x0.8) and no CPI one (x1.0),
///   but round 1's CPI x1.25 (and round 3's x0.8) is beyond the band: CPI never
///   waives, per pair: FAIL on CPU, saying so;
/// - the lower clock, but head's 9th call counted for half its CPU
///   (STUB_UNCOVER_CALL): the round total is not covered, so no clock and no
///   label: FAIL on CPU and wall.
///
/// Proofs (2026-11-28), each break alone, red, restored, green: never judged
/// on instructions (`decided = False`) -> "a CLOCK row with equal instructions
/// failed on CPU or wall" (red); the instruction limit off (`ok=True`) ->
/// "instructions x1.03 on a CLOCK row passed" (red); `clock_judgment`'s partial
/// check off -> "a partial round call let the round total be judged on
/// instructions (call true, total true, row true)" (red); the rounds' CPI
/// taken on the row's median, not per pair -> "a CPI excess in one round hid
/// behind the medians" (red). TLS-130 review r3's (2026-11-26, under
/// TLS-111's advisory, each alone, red, restored, green): `timed_call` dropping
/// the call's reason (`partial = None`); the round total's join of its calls'
/// reasons off (`partial=None`). TLS-111 round 4: the round total's `covered`
/// from `any` record instead of `all` (red).
#[cfg(target_os = "linux")]
#[test]
fn speed_a_clock_row_is_judged_on_instructions() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |head: &str, extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_ROUND_BURN_S", "0.4"),
            ("STUB_ROUND_HEAD", head),
            // Both PMUs counted: a `<not counted>` PMU is partial (TLS-130 r2).
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(
            dir.path(),
            "1.0",
            &["--rounds", "3", "--max-rounds", "3"],
            &env,
        );
        (dir, code, text)
    };
    // A CPU failure on the round total that was not judged on instructions.
    let fails_on_cpu = |code: Option<i32>, text: &str| {
        code == Some(1)
            && text.contains("FAIL: round-total: CPU time x1.")
            && !text.contains("JUDGED ON INSTRUCTIONS")
    };
    let read_json = |dir: &tempfile::TempDir| -> serde_json::Value {
        // The stub's state folder is named after the extra arguments.
        serde_json::from_str(
            &std::fs::read_to_string(
                dir.path()
                    .join("state---rounds-3---max-rounds-3/out/speed.json"),
            )
            .unwrap(),
        )
        .unwrap()
    };

    let clock = "1.35:1,1.35:1,1.35:1";
    let cases: [(&str, &[(&str, &str)]); 6] = [
        (clock, &[]),
        (clock, &[("STUB_INSTR_HEAD", "1.03")]),
        ("1:1.35,1:1.35,1:1.35", &[]),
        (clock, &[("STUB_PARTIAL_CALL", "9")]),
        ("1:1.25,1.25:1,1.25:0.8", &[]),
        (clock, &[("STUB_UNCOVER_CALL", "9")]),
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .map(|&(head, extra)| s.spawn(move || run(head, extra)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let mut results = results.into_iter();

    // A CLOCK row with equal instructions and a wall failure: PASS.
    let (dir, code, text) = results.next().unwrap();
    let v = speed_verdict(&text);
    assert!(
        code == Some(0)
            && v.starts_with("cdo-speed: PASS")
            && v.contains(" JUDGED ON INSTRUCTIONS (1 CLOCK row(s), owner decision q-20261128T044232-d365aaec): ")
            && v.contains("round-total: instructions x1.0000 (within x1.02) on a CLOCK x0.7")
            // x1.34-x1.35 measured: over both limits (1.2, 1.3) either way.
            && v.contains("CPU x1.3")
            && v.contains(" and wall x1.3")
            && v.contains(" not judged")
            && !text.contains("FAIL: round-total"),
        "a CLOCK row with equal instructions failed on CPU or wall: {text}"
    );
    let json = read_json(&dir);
    let total = json["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["call"] == "round-total")
        .unwrap()
        .clone();
    assert!(
        json["verdict"] == "PASS"
            && total["clock_judgment"]["judged"] == true
            && total["clock_judgment"]["ok"] == true
            && json["clock_judged"].as_array().unwrap().len() == 1,
        "{json}"
    );

    // The same row with instructions x1.03: FAIL on the instructions.
    let (_dir, code, text) = results.next().unwrap();
    assert!(
        code == Some(1)
            && text
                .contains("FAIL: round-total: instructions x1.0300 (over x1.02) on a CLOCK x0.7")
            && !text.contains("FAIL: round-total: CPU time")
            && !text.contains("FAIL: round-total: wall time"),
        "instructions x1.03 on a CLOCK row passed: {text}"
    );

    // No CLOCK label: CPU and wall judge as before.
    let (_dir, code, text) = results.next().unwrap();
    assert!(
        fails_on_cpu(code, &text)
            && text
                .lines()
                .any(|l| l.contains("FAIL: round-total: wall time x1.") && !l.contains("CLOCK")),
        "a wall failure with no CLOCK label passed: {text}"
    );

    // TLS-130 review r3 (sol): head's 9th call (a round call) counted partial
    // (STUB_PARTIAL_CALL): FAIL, saying why; the call's record carries
    // `partial`, and the round-total row the reason joined from that call
    // (head's round-total record is judged in memory and not written to
    // speed.json, so the row's text is where the join shows).
    let (dir, code, text) = results.next().unwrap();
    let json = read_json(&dir);
    let records = json["records"].as_array().unwrap();
    let call = records.iter().any(|r| {
        r["total"] != true && r["side"] == "head" && r["round"] != 0 && r["partial"].is_string()
    });
    // The joined reason: "head round-total r<k>: <call>: instructions ran <n> ms
    // less than its largest enabled time over the PMUs (running share 89.0000 %)"
    // (TLS-143: perf -v's exact ns).
    let total = json["rows"].as_array().unwrap().iter().any(|r| {
        r["call"] == "round-total"
            && r["partial"].as_str().is_some_and(|p| {
                p.contains("head round-total r")
                    && p.contains(": instructions ran ")
                    && p.contains("(running share 89.0000 %)")
            })
    });
    let row = json["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["call"] == "round-total" && r["partial"].is_string());
    let says_why = |what: &str| {
        text.lines().any(|l| {
            l.contains(&format!("FAIL: round-total: {what} time x1."))
                && l.contains("(a CLOCK x0.7")
                && l.contains(
                    "not judged on instructions: a count may be partial: head round-total r",
                )
        })
    };
    assert!(
        fails_on_cpu(code, &text) && says_why("CPU") && says_why("wall") && call && total && row,
        "a partial round call let the round total be judged on instructions (call {call}, \
         total {total}, row {row}): {text}"
    );

    // One pair's CPI excess behind the row's medians: CPI never waives.
    let (_dir, code, text) = results.next().unwrap();
    assert!(
        fails_on_cpu(code, &text)
            && speed_verdict(&text).contains(" CLOCK: ")
            && text
                .lines()
                .any(|l| l.contains("FAIL: round-total: CPU time x1.")
                    && l.contains("cycles per instruction x1.250")
                    && l.contains("(CPI never waives)")),
        "a CPI excess in one round hid behind the medians: {text}"
    );

    // Not covered: no clock, no label, CPU and wall judge.
    let (_dir, code, text) = results.next().unwrap();
    assert!(
        fails_on_cpu(code, &text) && text.contains("NOT COVERED"),
        "an uncovered round call let the round total be judged on instructions: {text}"
    );
}

/// ⟨TLS-168⟩ TLS-111 review r4's and r5's cases under the owner's rule (a CLOCK
/// row judged on its user-mode instructions). Under the stub clock both sides'
/// judged calls declare 2 s of wall-only time (STUB_SLEEP_S, `stubSleptS`), so
/// wall stays far under 1.6 whatever the CPU and the host's load; positional
/// factor off:
/// - head's clock x0.83 (STUB_SLOW_HEAD 1.2) with x1.4 cycles per instruction:
///   a CLOCK label, but CPI never waives: FAIL on CPU, saying so. (Fable
///   suggested 1.17 and 1.35: 1/1.17 is x0.855, under 2 % from the 15 % CLOCK
///   band, so the label itself could flicker on /proc ticks.)
/// - review r5 (sol), passes that mix: head's build at CPU x1.4 in both passes,
///   its clock x0.6 with cycles per instruction x0.80 in pass 1 and x3.27 with
///   x0.37 in pass 2 (STUB_BUILD_HEAD_PASS slow:cpi:sys): a CLOCK label (x1.25,
///   the passes' mean), but its CPI's mean (x0.54) is beyond the band: FAIL on
///   CPU;
/// - head's clock x0.5 (STUB_SLOW_HEAD 2) plus kernel time of 0.45x its base
///   work on the build (STUB_SYS_HEAD; sol's case): CPU x2.45 with user-mode
///   instructions and cycles per instruction equal: judged on instructions,
///   PASS, the verdict saying the CPU x2.4 it did not judge. The count is
///   user-mode only, so kernel time is not judged on a CLOCK row (owner,
///   q-20261128T122111-e14ba52e).
///
/// Proof (2026-11-28): no CPI check on a warm-up row (`cpis = []` when warm)
/// -> "CPI x1.4: judged on instructions" and "mixed passes: judged on
/// instructions" (red); restored, green. The rounds' per-pair arm is proven in
/// `speed_a_clock_row_is_judged_on_instructions`.
#[cfg(target_os = "linux")]
#[test]
fn speed_clock_judgment_takes_no_cpi_excess() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |extra: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut env = vec![
            ("CDO_SPEED_INSTR", "1"),
            ("CDO_SPEED_PERF", perf.as_str()),
            ("STUB_SECOND_FACTOR", "1.0"),
            ("STUB_SLEEP_S", "2"),
            // Both PMUs counted, so only the guard under test withholds (TLS-130 r2).
            ("STUB_PERF_SPLIT", "0.3"),
        ];
        env.extend_from_slice(extra);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        (dir, code, text)
    };
    let cases: [&[(&str, &str)]; 3] = [
        &[("STUB_SLOW_HEAD", "1.2"), ("STUB_CPI_HEAD", "1.4")],
        &[
            ("STUB_BUILD_S", "1.0"),
            (
                "STUB_BUILD_HEAD_PASS",
                "1.667:0.798:0.0877,0.306:0.366:3.52",
            ),
        ],
        &[("STUB_SLOW_HEAD", "2.0"), ("STUB_SYS_HEAD", "0.45")],
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = cases
            .iter()
            .map(|&extra| s.spawn(move || run(extra)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    // Every case is checked before the test fails, so a break shows each one.
    let mut wrong: Vec<String> = ["CPI x1.4", "mixed passes"]
        .iter()
        .zip(&results)
        .filter(|(_, (_dir, code, text))| {
            !(*code == Some(1)
                && speed_verdict(text).contains(" CLOCK: ")
                && text.lines().any(|l| {
                    l.contains("FAIL: build: CPU time x") && l.contains("(CPI never waives)")
                })
                && !text.contains("FAIL: build: wall")
                && !text.contains("JUDGED ON INSTRUCTIONS"))
        })
        .map(|(what, (_dir, _code, text))| {
            format!("{what}: judged on instructions (or the case did not hold): {text}")
        })
        .collect();
    let (_dir, code, text) = &results[2];
    let v = speed_verdict(text);
    if !(*code == Some(0)
        && v.contains(" JUDGED ON INSTRUCTIONS (")
        && v.contains("build: instructions x1.0000 (within x1.02) on a CLOCK x0.")
        && v.contains("CPU x2.4")
        // The system seconds beside it (Fable r1): the kernel time rose.
        && v.contains(" (system 0.0"))
    {
        wrong.push(format!(
            "kernel time: not judged on instructions, or not said: {text}"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ⟨TLS-130 reviews r1 and r2, sol and Fable; TLS-168⟩ A count that may be
/// partial never lets a CLOCK row be judged on its instructions: no bound on
/// what it lost is sound (the sides' normal running-time excess differs, and
/// lost time need not have run at the call's average rate), so `clock_judgment`
/// judges no row where either side's count in any pair is partial
/// (`partial_count`) or not shown to cover its call. Through real `perf stat
/// -x,` rows (`perf_parse`, `partial_count`), `judge_warm`, `judge` and
/// `clock_judgment`, on a warm-up build, base 40 s CPU, all user time:
/// - sol r2's shape: head CPU and wall x1.54, instructions x1.019, head's
///   `cpu_atom` group `<not counted>` (a pinned group lost after its tasks ran
///   there), and the same with base's;
/// - Fable r2's: head CPU and wall x1.45, instructions x0.985, head's running %
///   summed to 99 over the PMUs (80 + 19: review r3, sol, the case a truncation
///   allowance let through);
/// - Fable r3's: every PMU counted, running 90 % of the CPU seconds (under
///   `covers`' band), its instructions and clock kept by hand.
///
/// Each partial row is not judged and says why (`row["partial"]`). Controls:
/// the same numbers from whole counts (both PMUs counted, 84 % and 36 %), with
/// the clock alone explaining the CPU (cycles per instruction x1.0), are judged
/// on instructions, so only the partial rule withholds. A rounds row: whole
/// rounds judged (control); a partial count in round 1 (over the CPU limit) or
/// round 2 (under it) keeps the row's limits. `partial_count` itself: a hybrid
/// split and a plain 100 % are whole; a `<not counted>` PMU, 80 + 19 and a
/// plain 97.8 % are partial. TLS-143: perf -v's exact ns decide, so the real
/// `true` rows that perf's CSV cut to 93 + 6 are whole with their -v lines and
/// partial without them; a gap of COUNT_SKEW_NS between the summed running time
/// and the largest enabled time is whole, one ns more partial; the probe's real
/// A9 count (enabled times 8948 ns apart) is whole. TLS-173: the probe's real
/// preempted count (shares summing to 1.002, 61 % lost) reads partial and
/// uncovered. TLS-130's real count from a process starting threads during it
/// (summed running time above every enabled time) reads whole. The end-to-end
/// path
/// (a stub run's verdict and speed.json) is pinned in
/// `speed_a_warm_clock_row_is_judged_on_instructions_and_keeps_its_wall` and
/// `speed_a_clock_row_is_judged_on_instructions`.
///
/// Proof (2026-11-28): `clock_judgment`'s partial check off -> "a partial
/// count was judged on instructions: sol r2 (head), sol r2 (base), Fable r2,
/// Fable r3 (head not covered)" (red); restored, green.
/// TLS-130 review r3 (2026-11-26, under TLS-111's advisory; the guards are
/// unchanged): `partial_count`'s `<not counted>` arm off (`lost = []`) -> "sol
/// r2 (head): the row does not say why (no `partial`)" (red); its running-%
/// arm off (`total < 0`) -> "Fable r2: the row does not say why" (red);
/// `judge`'s coverage arm off -> "Fable r3 (head not covered): the row does not
/// say why" (red). Each restored, green. TLS-143 and TLS-173 (2026-11-30):
/// `partial_count`'s gap check off -> "Fable r2: the row does not say why (no
/// `partial`)" (red); `COUNT_SKEW_NS = 0` -> "the probe's whole A9 count read
/// partial: instructions ran 0.009 ms less than its largest enabled time"
/// (red); the allowance doubled (`gap > 2 * COUNT_SKEW_NS`) -> "a gap 1 ns over
/// COUNT_SKEW_NS (100000) read whole" (red); `covers` passing any running time
/// under 0.7 of the CPU (arm C's shape only) -> "covers: arm C's preempted count
/// covered its call" (red). Each restored, green. TLS-143 r1 (Fable): a count
/// taken as partial when its PMUs' enabled times differ by more than
/// COUNT_SKEW_NS -> "TLS-130's whole count (threads started during it) read
/// partial" (red, that fixture alone); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_a_partial_count_is_never_judged_on_instructions() {
    let py = r#"
import importlib.machinery, importlib.util, sys
loader = importlib.machinery.SourceFileLoader("cdo_speed", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("cdo_speed", loader))
loader.exec_module(m)
E = m.HYBRID_EVENTS

def csv(instr, cycles, ns, form):
    # `perf stat -v --no-scale -x,` output, the real shapes: "whole" split 70/30
    # at 84 % and 36 %; "atom lost" cpu_atom `<not counted>`; "short" 80 % and
    # 19 %. TLS-143: each row's -v line, its enabled ns its running ns over its
    # share.
    if form == "atom lost":
        return (f"cpu_core/instructions/u: {int(instr)} {int(ns)} {int(ns)}\n"
                f"cpu_core/cycles/u: {int(cycles)} {int(ns)} {int(ns)}\n"
                f"cpu_atom/instructions/u: 0 {int(ns)} 0\n"
                f"cpu_atom/cycles/u: 0 {int(ns)} 0\n"
                f"{int(instr)},,cpu_core/instructions/u,{int(ns)},100.00,,\n"
                f"{int(cycles)},,cpu_core/cycles/u,{int(ns)},100.00,,\n"
                "<not counted>,,cpu_atom/instructions/u,0,0.00,,\n"
                "<not counted>,,cpu_atom/cycles/u,0,0.00,,\n")
    pc, pa = {"whole": (84, 36), "short": (80, 19)}[form]
    out = ""
    for pmu, f, pct in (("cpu_core", 0.7, pc), ("cpu_atom", 0.3, pa)):
        run, ena = int(ns * f), int(ns * f * 100 / pct)
        out += (f"{pmu}/instructions/u: {int(instr * f)} {ena} {run}\n"
                f"{pmu}/cycles/u: {int(cycles * f)} {ena} {run}\n"
                f"{int(instr * f)},,{pmu}/instructions/u,{run},{pct}.00,,\n"
                f"{int(cycles * f)},,{pmu}/cycles/u,{run},{pct}.00,,\n")
    return out

def rec(side, p, cpu, instr, cycles, form):
    # "uncovered" (review r3, Fable): every PMU counted, running time 90 % of
    # the CPU seconds (under `covers`' band). `timed_call` drops such a count;
    # here its instructions and clock are kept BY HAND, so only `judge`'s
    # coverage arm can withhold the advisory.
    uncovered = form == "uncovered"
    ns = cpu * 1e9 * (0.9 if uncovered else 1.0)
    parsed = m.perf_parse(csv(instr, cycles, ns, "whole" if uncovered else form), E)
    if parsed is None:
        sys.exit(f"precondition: {form} parses")
    i = m.kind_total(parsed[0], "instructions")
    c = m.kind_total(parsed[0], "cycles")
    running = m.kind_total(parsed[1], "instructions") / 1e9
    covered = m.covers(running, cpu)
    if covered == uncovered:
        sys.exit(f"precondition: {form} {'covers' if covered else 'does not cover'}")
    return dict(call="build", side=side, round=0, warm_pass=p, wall=cpu, cpu=cpu, sha="",
                load=1.0, instr=i, cycles=c, user=cpu, sys=0.0, running_s=running,
                covered=covered, partial=m.partial_count(parsed),
                **m.clock_cpi(c, cpu, i, True))

def build_row(cpu_ratio, ir, cr, head_form, base_form="whole"):
    # Measured: head CPU and wall x cpu_ratio, instructions x ir, clock x cr.
    recs = []
    for p in range(2):
        hc = 40.0 * cpu_ratio
        recs.append(rec("base", p, 40.0, 1e11, 1.2e11, base_form))
        recs.append(rec("head", p, hc, 1e11 * ir, 1.2e11 * cr * hc / 40, head_form))
    rows = m.judge_warm(recs)
    if len(rows) != 1 or not rows[0]["judged"]:
        sys.exit(f"precondition: one judged build row: {rows}")
    return rows[0]

# (name, CPU ratio, instructions, head form, base form). The clock is chosen so
# the whole control's cycles per instruction are equal (x1.0): clock = ir / cpu.
cases = [
    ("sol r2 (head)", 1.54, 1.019, "atom lost", "whole"),
    ("sol r2 (base)", 1.54, 1.019, "whole", "atom lost"),
    ("Fable r2", 1.45, 0.985, "short", "whole"),
    ("Fable r3 (head not covered)", 1.54, 1.019, "uncovered", "whole"),
]
judged = []
for name, cpu, ir, hf, bf in cases:
    cr = ir / cpu
    control = build_row(cpu, ir, cr, "whole")
    cj = m.clock_judgment(control)
    if not (cj and cj["judged"] and cj["ok"]):
        sys.exit(f"control ({name}): the same numbers from whole counts not judged on "
                 f"instructions: {cj}")
    row = build_row(cpu, ir, cr, hf, bf)
    if not row.get("partial"):
        sys.exit(f"{name}: the row does not say why (no `partial`)")
    cj = m.clock_judgment(row)
    if cj is not None and cj["judged"]:
        judged.append(name)
if judged:
    sys.exit(f"a partial count was judged on instructions: {', '.join(judged)}")

# A rounds row: head CPU x1.25 in rounds 1 and 3 (over the 1.2 limit), x1.1 in
# round 2, each from a lower clock alone (cycles per instruction equal). Whole
# rounds are judged on instructions (control); a partial count in ANY round,
# one under the limit too, keeps the row's CPU limit.
def rounds_row(partial_round, spec=((1, 1.25, 1 / 1.25), (2, 1.1, 1 / 1.1),
                                     (3, 1.25, 1 / 1.25))):
    # spec: (round, head CPU and wall ratio, head clock ratio); instructions equal.
    recs = []
    for rnd, ratio, clock in spec:
        for side, cpu, cr in (("base", 10.0, 1.0), ("head", 10.0 * ratio, clock)):
            form = "atom lost" if side == "head" and rnd == partial_round else "whole"
            r = rec(side, 0, cpu, 1e10, 1.2e10 * cr * cpu / 10, form)
            recs.append(dict(r, call="query", round=rnd))
    return next(r for r in m.judge(recs)[0] if r["call"] == "query")
cj = m.clock_judgment(rounds_row(None))
if not (cj and cj["judged"] and cj["ok"]):
    sys.exit(f"control: whole rounds at a lower clock not judged on instructions: {cj}")
for rnd in (1, 2):
    cj = m.clock_judgment(rounds_row(rnd))
    if cj is not None and cj["judged"]:
        sys.exit(f"a partial count in round {rnd} let the rounds row be judged on instructions")

def parsed(text, events=E):
    p = m.perf_parse(text, events)
    if p is None:
        sys.exit(f"precondition: parses: {text!r}")
    return p
# TLS-143: the real `true` rows (perf 7.0.14, 2026-11-21) at 93.7 % and 6.3 %,
# which perf's CSV cut to 93 + 6 = 99. Their -v lines were not kept; these are
# built as perf prints them for one task (both PMUs enabled for its whole time,
# 2590713 + 173406 = 2764119 ns, as in the 2026-11-30 capture in
# `speed_perf_parsing_and_warm_judging`), so
# the exact shares sum to 1.
cut = ("145690,,cpu_core/instructions/u,2590713,93.00,,\n"
       "362574,,cpu_core/cycles/u,2590713,93.00,,\n"
       "0,,cpu_atom/instructions/u,173406,6.00,,\n"
       "0,,cpu_atom/cycles/u,173406,6.00,,\n")
exact = ("cpu_core/instructions/u: 145690 2764119 2590713\n"
         "cpu_core/cycles/u: 362574 2764119 2590713\n"
         "cpu_atom/instructions/u: 0 2764119 173406\n"
         "cpu_atom/cycles/u: 0 2764119 173406\n") + cut
plain = ("instructions:u: 10 {e} {r}\ncycles:u: 20 {e} {r}\n"
         "10,,instructions:u,{r},{p},,\n20,,cycles:u,{r},{p},,\n")
for name, text, events, whole in [
    ("hybrid split", csv(1e9, 2e9, 1e9, "whole"), E, True),
    ("plain 100 %", plain.format(e=500, r=500, p="100.00"), m.PLAIN_EVENTS, True),
    ("a PMU not counted", csv(1e9, 2e9, 1e9, "atom lost"), E, False),
    ("80 + 19 (review r3)", csv(1e9, 2e9, 1e9, "short"), E, False),
    ("the real `true`, cut to 93 + 6 by perf's CSV, exact by -v", exact, E, True),
    ("the same without perf -v's enabled times", cut, E, False),
    ("plain 97.8 %", plain.format(e=511000000, r=500000000, p="97.00"), m.PLAIN_EVENTS,
     False),
]:
    if (m.partial_count(parsed(text, events)) is None) != whole:
        sys.exit(f"partial_count: {name} read {'partial' if whole else 'whole'}")

# TLS-143: the allowance is COUNT_SKEW_NS of running time, summed over the
# PMUs, short of the largest enabled time: at it whole, one ns over partial.
def gap_text(gap, ena=10**9, core=600000000):
    out = ""
    for pmu, run in (("cpu_core", core), ("cpu_atom", ena - gap - core)):
        p = f"{100 * run // ena}.00"
        out += (f"{pmu}/instructions/u: 7 {ena} {run}\n{pmu}/cycles/u: 9 {ena} {run}\n"
                f"7,,{pmu}/instructions/u,{run},{p},,\n9,,{pmu}/cycles/u,{run},{p},,\n")
    return out
if m.partial_count(parsed(gap_text(m.COUNT_SKEW_NS))) is not None:
    sys.exit(f"partial_count: a gap of COUNT_SKEW_NS ({m.COUNT_SKEW_NS} ns) read partial")
if m.partial_count(parsed(gap_text(m.COUNT_SKEW_NS + 1))) is None:
    sys.exit(f"partial_count: a gap 1 ns over COUNT_SKEW_NS ({m.COUNT_SKEW_NS}) read whole")

# The probe's counts (TLS-143, run-20261130-armc, real perf -v output). A9, no
# rival: cpu_core's enabled time 8948 ns under cpu_atom's, the running time
# summed equal to cpu_core's: whole within the allowance.
a9 = ("cpu_core/instructions/u: 208732742221 188146250977 95426192356\n"
      "cpu_core/cycles/u: 171229871256 188146250977 95426192356\n"
      "cpu_atom/instructions/u: 91268134207 188146259925 92720058621\n"
      "cpu_atom/cycles/u: 109597997538 188146259925 92720058621\n"
      "208732742221,,cpu_core/instructions/u,95426192356,50.00,,\n"
      "171229871256,,cpu_core/cycles/u,95426192356,50.00,,\n"
      "91268134207,,cpu_atom/instructions/u,92720058621,49.00,,\n"
      "109597997538,,cpu_atom/cycles/u,92720058621,49.00,,\n")
if m.partial_count(parsed(a9)) is not None:
    sys.exit(f"partial_count: the probe's whole A9 count read partial: "
             f"{m.partial_count(parsed(a9))}")
# TLS-130's probe, stop 1 (probe-pinned-2026-11-25.log, real perf -v output): a
# process starting 6 threads and 3 children during the count, nothing
# competing. Enabled 0.994 s and 1.349 s, running 0.630 + 0.809 = 1.439 s: the
# summed running time passes every enabled time. Whole (Fable, TLS-143 r1).
tls130 = ("cpu_core/instructions/u: 1650244957 993990757 630219835\n"
          "cpu_core/cycles/u: 730965337 993990757 630219835\n"
          "cpu_atom/instructions/u: 2134559373 1349288593 809176901\n"
          "cpu_atom/cycles/u: 708380033 1349288593 809176901\n"
          "1650244957,,cpu_core/instructions/u,630219835,63.00,,\n"
          "730965337,,cpu_core/cycles/u,630219835,63.00,,\n"
          "2134559373,,cpu_atom/instructions/u,809176901,59.00,,\n"
          "708380033,,cpu_atom/cycles/u,809176901,59.00,,\n")
if m.partial_count(parsed(tls130)) is not None:
    sys.exit(f"partial_count: TLS-130's whole count (threads started during it) read "
             f"partial: {m.partial_count(parsed(tls130))}")
# TLS-173, C-long run 3: a CPU-wide pinned rival took the counters at 7.1 s of
# a 209.38 s CPU call; cpu_core's group stopped (enabled 28.0 s), cpu_atom's
# ran on (211 s). The shares sum to 1.002, as a whole count's; the count lost
# 61 %. It must read partial AND uncovered, so it is never judged on
# instructions (`clock_judgment`).
armc = ("cpu_core/instructions/u: 28018691660 27986858720 13795587456\n"
        "cpu_core/cycles/u: 22763696214 27986858720 13795587456\n"
        "cpu_atom/instructions/u: 87753461543 210928124976 107405329378\n"
        "cpu_atom/cycles/u: 105376388848 210928124976 107405329378\n"
        "28018691660,,cpu_core/instructions/u,13795587456,49.00,,\n"
        "22763696214,,cpu_core/cycles/u,13795587456,49.00,,\n"
        "87753461543,,cpu_atom/instructions/u,107405329378,50.00,,\n"
        "105376388848,,cpu_atom/cycles/u,107405329378,50.00,,\n")
pc = parsed(armc)
if not m.running_share(pc, "instructions") >= 1:
    sys.exit("precondition: arm C's shares sum to 1 or more")
if m.partial_count(pc) is None:
    sys.exit("partial_count: arm C's preempted count read whole")
if m.covers(m.kind_total(pc[1], "instructions") / 1e9, 209.38):
    sys.exit("covers: arm C's preempted count covered its call")
print("ok")
"#;
    let out = crate::clean_env::command("python3")
        .args(["-c", py])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .env("ALSEM_SPEED_CACHE", "/nonexistent/cdo-speed-cache")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.contains("ok"), "{text}");
}

/// ⟨TLS-130 review r3, Fable⟩ `scripts/ir-cache-acceptance` counts through
/// cdo-speed's `perf_parse`: its `run_counted` runs a command under a stub perf
/// that writes a fixed hybrid count (70/30, 1000 instructions, 2000 cycles)
/// and must read it. `perf_parse` gaining a third value made that script's
/// `counts, running = parsed` crash every counted run while every test stayed
/// green; this test runs the script's own parse path.
///
/// Mutation (2026-11-26): the unpacking restored -> "ValueError: too many
/// values to unpack" (red). Restored, green.
#[cfg(target_os = "linux")]
#[test]
fn ir_cache_acceptance_counts_through_cdo_speeds_parse() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let perf = bin.path().join("perf");
    std::fs::write(
        &perf,
        r#"#!/usr/bin/env python3
import os, sys
a = sys.argv[1:]
with open(a[a.index("-o") + 1], "w") as f:
    f.write("700,,cpu_core/instructions/u,7000,84.00,,\n"
            "1400,,cpu_core/cycles/u,7000,84.00,,\n"
            "300,,cpu_atom/instructions/u,3000,36.00,,\n"
            "600,,cpu_atom/cycles/u,3000,36.00,,\n")
cmd = a[a.index("--") + 1:]
os.execvp(cmd[0], cmd)
"#,
    )
    .unwrap();
    std::fs::set_permissions(&perf, std::fs::Permissions::from_mode(0o755)).unwrap();
    let py = r#"
import importlib.machinery, importlib.util, os, sys
loader = importlib.machinery.SourceFileLoader("ir_cache_acceptance", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("ir_cache_acceptance", loader))
loader.exec_module(m)
instr, cycles, cpu, wall, covered = m.run_counted(["true"], dict(os.environ),
                                                  m.speed.HYBRID_EVENTS)
if (instr, cycles) != (1000, 2000):
    sys.exit(f"run_counted read {instr} instructions, {cycles} cycles")
print("ok")
"#;
    let out = crate::clean_env::command("python3")
        .args(["-c", py])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/ir-cache-acceptance"
        ))
        .env("CDO_SPEED_PERF", &perf)
        .env("ALSEM_SPEED_CACHE", "/nonexistent/cdo-speed-cache")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.contains("ok"), "{text}");
}

/// ⟨TLS-104⟩ A host suspend during a timed call is labelled, never hidden: the
/// stub "sleeps" 5 s (the reading `CDO_HOST_SUSPENDED_FILE` rises) during head's
/// 2nd call. The run logs `host suspended 5 s during ...` and `speed.json` lists
/// it. ⟨TLS-190⟩ And the run is VOID, never PASS: exit 66, the anchored line
/// `cdo-speed: VOID: host suspended ...: nothing is judged; re-run`, speed.json
/// `verdict: "VOID"`, its `void` list, the line in `failed` (so `not failed`
/// never reads as a pass). The control: the same run with no suspend PASSes
/// with no label and empty lists.
///
/// Mutation (2026-11-20): `Suspends.note` never recording a rise -> no
/// "host suspended" line, no label (red); restored, green. Planned (TLS-190):
/// `Suspends.void` always None -> exit 0 PASS (red).
#[cfg(target_os = "linux")]
#[test]
fn speed_labels_a_host_suspend() {
    let run = |suspend: bool| {
        let dir = tempfile::tempdir().unwrap();
        let reading = dir.path().join("suspended");
        std::fs::write(&reading, "100").unwrap();
        let reading = reading.to_str().unwrap().to_string();
        let mut env = vec![("CDO_HOST_SUSPENDED_FILE", reading.as_str())];
        if suspend {
            env.extend([("STUB_SUSPEND_CALL", "2"), ("STUB_SUSPEND_S", "5")]);
        }
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        let json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("state-/out/speed.json")).unwrap(),
        )
        .unwrap();
        (code, text, json)
    };
    let (code, text, json) = run(true);
    assert_eq!(code, Some(66), "VOID, never judged: {text}");
    assert!(text.contains("host suspended 5 s during r0.1"), "{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with("cdo-speed: VOID: host suspended ")
                && l.contains("(clock: +")
                // ⟨TLS-312⟩ The HOT and heat-watch labels follow it.
                && l.contains(": nothing is judged; re-run")),
        "{text}"
    );
    assert!(!text.contains("cdo-speed: PASS"), "{text}");
    assert_eq!(json["verdict"], "VOID", "{json}");
    assert!(
        json["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f.as_str().unwrap().starts_with("VOID: host suspended")),
        "{json}"
    );
    assert!(
        json["void"]
            .as_array()
            .is_some_and(|v| !v.is_empty() && v.iter().all(|e| e["source"] == "clock")),
        "{json}"
    );
    // Each suspend is attributed to the head call it happened in (review: not to
    // the call after it), and that call's record carries it.
    let seen = json["suspended"].as_array().expect("suspended list");
    assert!(
        !seen.is_empty()
            && seen.iter().all(|s| s["seconds"] == 5.0
                && s["where"]
                    .as_str()
                    .is_some_and(|w| w.starts_with("during ") && w.ends_with(" head"))),
        "{json}"
    );
    let records = json["records"].as_array().expect("records");
    assert!(
        records.iter().any(|r| r["side"] == "head"
            && r["suspended_during"] == 5.0
            && r["suspended_before"] == 0),
        "{json}"
    );

    let (code, text, json) = run(false);
    assert_eq!(code, Some(0), "{text}");
    // (The hooks line names `CDO_HOST_SUSPENDED_FILE`: look for the label.)
    assert!(
        !text.contains(" SUSPENDED:") && !text.contains("host suspended"),
        "{text}"
    );
    assert_eq!(json["suspended"], serde_json::json!([]), "{json}");
    assert_eq!(json["void"], serde_json::json!([]), "{json}");
    assert_eq!(json["verdict"], "PASS", "{json}");
}

/// ⟨TLS-190⟩ VOID is decided before FAIL: a run whose memory ratio fails
/// (head declares 8 MiB more peak, x1.5) exits 1 FAIL with no suspend, and 66
/// VOID with one during a call. And the window is the whole timing, not only
/// the calls, and reads the host's suspend log: a suspend line written when the
/// first server starts (after the timing began, before its first timed call;
/// the clock flat) voids a run that would PASS. The same log line months
/// before: PASS.
///
/// Planned proofs: the VOID check moved after the FAIL return -> the first
/// suspended run exits 1 (red); `Suspends.void` reading the clock only (the
/// log arm of `window_check` dropped) -> the log case exits 0 (red).
#[cfg(target_os = "linux")]
#[test]
fn speed_is_void_before_fail_and_reads_the_suspend_log() {
    let run = |env: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let reading = dir.path().join("suspended");
        std::fs::write(&reading, "100").unwrap();
        let (reading, log) = (
            reading.to_str().unwrap().to_string(),
            dir.path().join("sleep.jsonl").to_str().unwrap().to_string(),
        );
        std::fs::write(
            &log,
            "{\"suspended\":\"2026-01-01T00:00:00Z\",\"resumed\":\"2026-01-01T00:30:00Z\",\"seconds\":1800,\"kind\":\"suspend\"}\n",
        )
        .unwrap();
        let mut all = vec![
            ("CDO_HOST_SUSPENDED_FILE", reading.as_str()),
            ("CDO_SLEEP_LOG", log.as_str()),
        ];
        all.extend_from_slice(env);
        let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &all);
        (code, text, speed_json(dir.path()))
    };
    let mem = ("STUB_PEAK_HEAD_KIB", "8192");
    let (code, text, json) = run(&[mem]);
    assert_eq!(
        code,
        Some(1),
        "precondition: the memory ratio fails: {text}"
    );
    assert_eq!(json["verdict"], "FAIL", "{json}");
    let (code, text, json) = run(&[mem, ("STUB_SUSPEND_CALL", "2"), ("STUB_SUSPEND_S", "5")]);
    assert_eq!(code, Some(66), "{text}");
    assert_eq!(json["verdict"], "VOID", "{json}");
    assert!(!text.contains("cdo-speed: FAIL"), "{text}");
    let (code, text, json) = run(&[("STUB_SLEEP_AT_START", "1")]);
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with("cdo-speed: VOID: host suspended 0 s (log: ")),
        "{text}"
    );
    assert!(
        json["void"]
            .as_array()
            .is_some_and(|v| v.iter().any(|e| e["source"] == "log")),
        "{json}"
    );
    let (code, text, _) = run(&[]);
    assert_eq!(
        code,
        Some(0),
        "an old suspend in the log is no overlap: {text}"
    );
}

/// ⟨TLS-190⟩ cdo-speed's runs that stop early (design test 7d). The suspends
/// are the clock's (`STUB_CLOCK_AT_START`: a 30 s rise at an exact point, no
/// PAD to straddle); the log is absent, so nothing near a window can drift into
/// it under load.
/// - "cannot run" (head's server refuses `initialize`) after a suspend only
///   before the first timed call (base's first server starts after the timing
///   began): exit 2, the setup error seen at once, not VOID;
/// - the same "cannot run" with the suspend inside the calls (head's server
///   starts after base's timed build): exit 66 VOID;
/// - a suspend before the first call and a call that then fails (head's build
///   exits 3): exit 66 VOID, not FAIL (the first call after a resume runs cold);
///   the control (the same failed call, no suspend) is FAIL, exit 1.
///
/// Planned proofs: the "cannot run" path checking the whole window instead of
/// the calls' -> the first case exits 66 (red); its VOID check removed -> the
/// second exits 2 (red); the CallFailed path's VOID check removed -> the third
/// exits 1 (red).
#[cfg(target_os = "linux")]
#[test]
fn speed_void_when_a_run_stops_early() {
    let run = |env: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let reading = dir.path().join("suspended");
        std::fs::write(&reading, "100").unwrap();
        let reading = reading.to_str().unwrap().to_string();
        let mut all = vec![("CDO_HOST_SUSPENDED_FILE", reading.as_str())];
        all.extend_from_slice(env);
        speed_with_stub(dir.path(), "1.0", &[], &all)
    };
    let void_line = |text: &str| {
        text.lines()
            .any(|l| l.starts_with("cdo-speed: VOID: host suspended 30 s (clock: +30 s)"))
    };

    let (code, text) = run(&[
        ("STUB_INIT_FAIL_HEAD", "1"),
        ("STUB_CLOCK_AT_START", "base:30"),
    ]);
    assert_eq!(code, Some(2), "a suspend before the calls only: {text}");
    assert!(text.contains("initialize failed"), "{text}");
    assert!(!text.contains("cdo-speed: VOID"), "{text}");
    // ⟨TLS-312 r1, sol⟩ A cold stop still says what the watch could not see (no
    // zone here, nothing HOT): its CANNOT RUN line carries the coverage note.
    assert!(
        text.contains("cdo-speed: CANNOT RUN (heat not watched: acpitz: no acpitz zone readable"),
        "{text}"
    );

    let (code, text) = run(&[
        ("STUB_INIT_FAIL_HEAD", "1"),
        ("STUB_CLOCK_AT_START", "head:30"),
    ]);
    assert_eq!(code, Some(66), "a suspend inside the calls: {text}");
    assert!(void_line(&text), "{text}");

    let (code, text) = run(&[("STUB_FAIL_CALL_HEAD", "1")]);
    assert_eq!(
        code,
        Some(1),
        "precondition: the failed call is a FAIL: {text}"
    );
    assert!(text.contains("cdo-speed: FAIL: r0.1 build"), "{text}");

    let (code, text) = run(&[
        ("STUB_FAIL_CALL_HEAD", "1"),
        ("STUB_CLOCK_AT_START", "base:30"),
    ]);
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.contains("cdo-speed: call failed: r0.1 build"),
        "{text}"
    );
    assert!(void_line(&text), "{text}");
    assert!(!text.contains("cdo-speed: FAIL"), "{text}");
}

/// ⟨TLS-104⟩ `scripts/host-suspended` reads the host's suspended seconds (a
/// whole number on a Linux host), and its test hook instead when set; an
/// unreadable hook file prints nothing and exits 1. cdo-slot's `status` says how
/// much of a hold's age the host spent suspended: the hold is taken at reading
/// 100, the reading moves to 160, and the status line names 60 s; the control
/// (unchanged reading) names none.
///
/// The hook files are written with no final newline: `host-suspended`'s first
/// form (`read ... || exit 1`) refused them, and this test found it.
///
/// Mutation (2026-11-20): `suspended_since` always printing `)` -> no "60 s of
/// it with the host suspended" (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn host_suspend_reading_and_slot_status() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/host-suspended");
    let real = crate::clean_env::command("bash")
        .arg(script)
        .output()
        .unwrap();
    assert!(real.status.success(), "{real:?}");
    let text = String::from_utf8_lossy(&real.stdout);
    assert!(text.trim().parse::<u64>().is_ok(), "{text:?}");
    let dir = tempfile::tempdir().unwrap();
    let reading = dir.path().join("suspended");
    let missing = crate::clean_env::command("bash")
        .arg(script)
        .env("CDO_HOST_SUSPENDED_FILE", &reading)
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());

    let slot = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");
    let holder = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(std::process::Command::new("sleep").arg("600"))
            .spawn()
            .unwrap(),
    );
    let cmd = |args: &[&str]| {
        crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
            .arg(slot)
            .args(args)
            .env("CDO_SLOT_DIR", dir.path().join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_HOST_SUSPENDED_FILE", &reading)
            .output()
            .unwrap()
    };
    std::fs::write(&reading, "100").unwrap();
    let pid = holder.0.id().to_string();
    let held = cmd(&["acquire", "t104", "test hold", "--bind", &pid]);
    assert!(held.status.success(), "{held:?}");
    let status = String::from_utf8_lossy(&cmd(&["status"]).stdout).into_owned();
    assert!(
        status.starts_with("held by t104") && !status.contains("suspended"),
        "{status}"
    );
    std::fs::write(&reading, "160").unwrap();
    let status = String::from_utf8_lossy(&cmd(&["status"]).stdout).into_owned();
    assert!(
        status.contains("60 s of it with the host suspended)"),
        "{status}\n{}",
        std::fs::read_to_string(dir.path().join("slot/status")).unwrap_or_default()
    );
}

/// ⟨TLS-103⟩ A stub run's verdict does not depend on the host's load: under
/// `speed_with_stub`'s stub clock (CDO_SPEED_TEST_WALL_IS_CPU) a call's wall
/// time is its CPU time. Here head's model build waits 1 s with no CPU
/// (STUB_HEAD_SLEEP_S), as a loaded host stretches it: about x3.5 in wall
/// against the 1.6 limit, the shape that failed TLS-102's stress run (x1.78).
/// The run still PASSes, judged on CPU alone.
///
/// The control (review, sol): the same delay with the stub clock off, where the
/// real wall is read. TLS-171: it used to assert that run's verdict, a FAIL on
/// wall, and failed ENG-179's retry (2026-11-29) under load: base's real walls
/// stretched too (to 5.84 s), and the mean wall ratio fell to x1.513, under 1.6.
/// A verdict built on two real walls cannot be load-proof, so the control now
/// asserts what load cannot move: with the hook on, head's builds record a wall
/// of exactly their declared CPU (0.4 s), although the stub slept 1 s; with it
/// off, every head build records at least that real 1 s (load only lengthens a
/// wall). And the hook never judges a real run: any value but `1`, or a run
/// without `--base-exe` and `--head-exe` (a gate builds its own binaries), is
/// refused before anything starts.
///
/// Mutations (2026-11-19): the hook dropped from `Server.call` (wall measured
/// again) -> "FAIL: build: wall time" (red); restored, green. The refusal
/// dropped from argument parsing -> the run without stub binaries is not
/// refused (red); restored, green. TLS-171 (2026-11-29): the declared readings
/// dropped from `Server.call` (/proc read again), beside a 4-core CPU hog ->
/// head's builds no longer recorded exactly 0.4 s (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_stub_verdicts_ignore_the_hosts_wall_time() {
    // Head's timed model builds and their recorded walls.
    let head_build_walls = |dir: &std::path::Path| -> Vec<f64> {
        speed_json(dir)["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["call"] == "build" && r["side"] == "head")
            .filter_map(|r| r["wall"].as_f64())
            .collect()
    };
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(dir.path(), "1.0", &[], &[("STUB_HEAD_SLEEP_S", "1")]);
    assert_eq!(
        code,
        Some(0),
        "a stretched wall time failed a stub run: {text}"
    );
    assert!(
        text.contains("test hooks set") && text.contains("CDO_SPEED_TEST_WALL_IS_CPU=1"),
        "{text}"
    );
    let on = head_build_walls(dir.path());
    assert!(
        on.len() >= 2 && on.iter().all(|w| (w - 0.4).abs() < 1e-9),
        "with the stub clock, head's builds record their declared CPU as wall: {on:?}\n{text}"
    );

    // The control: the stub clock off (an empty value removes it): the real
    // wall, at least the real sleep, whatever the host's load does to it.
    let off = tempfile::tempdir().unwrap();
    let (_code, text) = speed_with_stub(
        off.path(),
        "1.0",
        &[],
        &[
            ("STUB_HEAD_SLEEP_S", "1"),
            ("CDO_SPEED_TEST_WALL_IS_CPU", ""),
        ],
    );
    let walls = head_build_walls(off.path());
    assert!(
        walls.len() >= 2 && walls.iter().all(|w| *w >= 1.0),
        "without the stub clock, head's builds record the real wall: {walls:?}\n{text}"
    );

    // Never a real run: a value but `1`, or no stub binaries.
    let other = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        other.path(),
        "1.0",
        &[],
        &[("CDO_SPEED_TEST_WALL_IS_CPU", "0")],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("CDO_SPEED_TEST_WALL_IS_CPU is a test hook") && !text.contains("outputs in"),
        "refused before anything starts: {text}"
    );
    // One stub binary only (both are needed), and `--no-build` into a private
    // target: a refusal that regressed ends at "no binary at", never in cargo.
    let out = crate::clean_env::command("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(dir.path().join("ws"))
        .arg("--base-exe")
        .arg(dir.path().join("alsem"))
        .arg("--no-build")
        .env("CDO_SPEED_TEST_WALL_IS_CPU", "1")
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .env("ALSEM_SPEED_CACHE", dir.path().join("cache"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains("only with --base-exe and --head-exe"),
        "{text}"
    );
}

/// ⟨TLS-172⟩ Under the stub clock a server's peak memory is the one the stub
/// declares (`stubPeakKiB`: 12288 KiB + its 4 MiB ballast on both sides, plus
/// STUB_PEAK_HEAD_KIB on head, declared and never allocated), not its processes'
/// VmHWM, which host memory pressure could move on one side. With 8192 KiB more
/// declared on head: speed.json's peaks are exactly 16 and 24 MiB, and the run
/// fails on peak memory x1.50. The control, the stub clock off: the peaks are
/// the processes' real VmHWM, sampled (above 0), and the declared 24 MiB is not
/// head's peak.
///
/// Proof (2026-11-30): `peak_mib`'s declared branch off -> "the declared peaks
/// (16 and 24 MiB) were not what cdo-speed took: {base: 16.24, head: 16.30}"
/// (the real VmHWM; red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_stub_peak_memory_is_declared() {
    let run = |stub_clock: &str| {
        let dir = tempfile::tempdir().unwrap();
        let (code, text) = speed_with_stub(
            dir.path(),
            "1.0",
            &[],
            &[
                ("STUB_PEAK_HEAD_KIB", "8192"),
                ("CDO_SPEED_TEST_WALL_IS_CPU", stub_clock),
            ],
        );
        let peaks = speed_json(dir.path())["peaks_mib"].clone();
        (code, text, peaks)
    };
    let (code, text, peaks) = run("1");
    assert!(
        peaks["base"].as_f64() == Some(16.0) && peaks["head"].as_f64() == Some(24.0),
        "the declared peaks (16 and 24 MiB) were not what cdo-speed took: {peaks}\n{text}"
    );
    assert!(
        code == Some(1) && text.contains("FAIL: peak memory x1.50"),
        "a declared peak x1.50 did not fail the run: {text}"
    );
    // The stub clock off (an empty value removes the variable): the real path.
    let (_code, text, peaks) = run("");
    let (base, head) = (
        peaks["base"].as_f64().unwrap_or(0.0),
        peaks["head"].as_f64().unwrap_or(0.0),
    );
    assert!(
        base > 0.0 && head > 0.0 && head != 24.0,
        "without the stub clock the peaks were not the sampled VmHWM: {peaks}\n{text}"
    );
}

/// ⟨TLS-171⟩ Under the stub clock a call's user and system seconds are the ones
/// the stub declares (`stubUserS`, `stubSysS`), not /proc's: ENG-179's landing
/// (2026-11-29) failed `speed_cpu_advisory_scales_user_time_only_and_by_size`
/// when host load moved a stub build's /proc user time (0.11 s of it) and its
/// clock fell inside the CLOCK band the case was set up to clear. A build of
/// 0.4037 s (STUB_BUILD_S: off the 10 ms tick grid, so /proc can never read it)
/// and head's kernel time of 0.5x that (STUB_SYS_HEAD): every timed build
/// records exactly 0.4037 s of user time, base's 0 s of system time and head's
/// 0.20185 s, and the stub perf's running time equals that user plus system
/// time (Fable r1: `covered` alone would also hold were perf reading /proc).
/// Then the same run with the real burns three times what is declared
/// (STUB_BURN_SKEW 3, as host load skews /proc): the same readings and the same
/// verdict (exit and FAIL lines).
///
/// Proof (2026-11-29): the declared readings dropped from `Server.call` (/proc
/// read again), beside a 4-core CPU hog -> "skew x1: the stub's declared CPU was
/// not what cdo-speed recorded" (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn speed_stub_cpu_readings_are_declared() {
    let bin = tempfile::tempdir().unwrap();
    let perf = stub_perf(bin.path());
    let run = |skew: &str| {
        let dir = tempfile::tempdir().unwrap();
        let (code, text) = speed_with_stub(
            dir.path(),
            "1.0",
            &[],
            &[
                ("CDO_SPEED_INSTR", "1"),
                ("CDO_SPEED_PERF", perf.as_str()),
                ("STUB_PERF_SPLIT", "0.3"),
                ("STUB_BUILD_S", "0.4037"),
                ("STUB_SYS_HEAD", "0.5"),
                ("STUB_SECOND_FACTOR", "1.0"),
                ("STUB_BURN_SKEW", skew),
            ],
        );
        let json = speed_json(dir.path());
        (code, text, json)
    };
    let exact =
        |v: &serde_json::Value, want: f64| v.as_f64().is_some_and(|x| (x - want).abs() < 1e-9);
    // The FAIL lines, the verdict a skew must not move.
    let fails = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.starts_with("cdo-speed: FAIL"))
            .map(str::to_string)
            .collect()
    };
    let mut verdicts = Vec::new();
    for skew in ["1", "3"] {
        let (code, text, json) = run(skew);
        let builds: Vec<_> = json["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["call"] == "build")
            .collect();
        assert!(
            builds.len() >= 4
                && builds.iter().all(|r| {
                    let sys = if r["side"] == "head" {
                        0.4037 * 0.5
                    } else {
                        0.0
                    };
                    exact(&r["user"], 0.4037)
                        && exact(&r["sys"], sys)
                        && r["running_s"]
                            .as_f64()
                            .is_some_and(|s| (s - (0.4037 + sys)).abs() < 1e-6)
                        && r["covered"] == true
                }),
            "skew x{skew}: the stub's declared CPU was not what cdo-speed recorded: \
             {builds:?}\n{text}"
        );
        verdicts.push((code, fails(&text), text));
    }
    assert!(
        verdicts[0].0 == verdicts[1].0 && verdicts[0].1 == verdicts[1].1,
        "a skewed /proc moved the verdict:\n{}\n\n{}",
        verdicts[0].2,
        verdicts[1].2
    );
}

/// TLS-65 and TLS-79: the warm-up is timed twice, on fresh server pairs, the
/// second pass with every call's side order flipped, and judged on the
/// geometric mean of the two ratios (TLS-65); and each side's model build is
/// timed with the other side's server closed (TLS-79). The stub's model build
/// is 50 % slower while another server is alive (the measured cause) and its
/// test universe 50 % slower when second in its pair (a positional factor).
/// - One pass: the build reads ~x1.00 (no other server alive while it is
///   timed); warm-tests shows the whole positional factor, x0.67 (base is
///   second for it in pass 1, its order flipped per call);
/// - two passes: the build ~x1.00 in each; warm-tests one ratio each way (> 1.3
///   and < 0.8) with exactly their geometric mean, near 1.
///
/// Mutations: the second pass not flipped -> warm-tests x1.50 both times ->
/// FAIL; the warm-up judged on one pass (`round=1`) -> one ratio (Fable r1);
/// TLS-79 (2026-11-16): the original scheduling restored (both servers started,
/// then `run_round(0)` with the build first: the second side builds while the
/// first holds its model) -> the one-pass build reads x1.50 and fails.
#[cfg(target_os = "linux")]
#[test]
fn speed_warm_up_cancels_the_second_side_penalty() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(dir.path(), "0.5", &["--warm-samples", "1"], &[]);
    assert!(code == Some(0) || code == Some(1), "{text}");
    assert!(!text.contains("FAIL: build: CPU"), "{text}");
    let one: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("state---warm-samples-1/out/speed.json")).unwrap(),
    )
    .unwrap();
    let row = |call: &str| {
        one["warm_rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["call"] == call)
            .unwrap_or_else(|| panic!("{call} in warm_rows"))["cpu"]["ratio"]
            .as_f64()
            .unwrap()
    };
    // The precondition: one pass shows the whole positional factor (x1/1.5).
    let t = row("warm-tests");
    assert!(
        (0.6..0.73).contains(&t),
        "precondition: one pass reads warm-tests at ~x0.67: x{t}"
    );
    let r = row("build");
    assert!(
        (0.9..1.1).contains(&r),
        "the build is timed with no other server alive: x{r}"
    );

    let (code, text) = speed_with_stub(dir.path(), "0.5", &[], &[]);
    // The CPU judgment is the deterministic part (the stub burns exact CPU);
    // only a CPU failure may not appear. (Wall equals CPU here under the stub
    // clock, TLS-103; it was the host's when sol r1 wrote this.)
    assert!(
        !text.contains("FAIL: build: CPU") && !text.contains("FAIL: warm-tests: CPU"),
        "two flipped samples pass the CPU limit: {text}"
    );
    assert!(code == Some(0) || code == Some(1), "{text}");
    assert!(text.contains("by pass; load 0.5-0.5)"), "{text}");
    assert!(
        text.contains("head builds first"),
        "the second pass flips: {text}"
    );
    let json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("state-/out/speed.json")).unwrap(),
    )
    .unwrap();
    for call in ["build", "warm-tests"] {
        let row = json["warm_rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["call"] == call)
            .unwrap_or_else(|| panic!("{call} in warm_rows"));
        let ratios: Vec<f64> = row["cpu"]["ratios"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect();
        assert_eq!(ratios.len(), 2, "{call}: one ratio per pass: {ratios:?}");
        let hi = ratios.iter().cloned().fold(f64::MIN, f64::max);
        let lo = ratios.iter().cloned().fold(f64::MAX, f64::min);
        if call == "build" {
            assert!(
                hi < 1.1 && lo > 0.9,
                "build: no penalty in either pass: {ratios:?}"
            );
        } else {
            assert!(
                hi > 1.3 && lo < 0.8,
                "{call}: one pass each way: {ratios:?}"
            );
        }
        let ratio = row["cpu"]["ratio"].as_f64().unwrap();
        assert!(
            (0.9..1.1).contains(&ratio),
            "{call}: the geometric mean cancels: {ratio}"
        );
        // Exactly the geometric mean, for CPU and wall (sol r1: the plain
        // mean, x1.083 here, would also fall in the range above).
        for m in ["cpu", "wall"] {
            let rs: Vec<f64> = row[m]["ratios"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap())
                .collect();
            let want = (rs[0] * rs[1]).sqrt();
            let got = row[m]["ratio"].as_f64().unwrap();
            assert!(
                (got - want).abs() < 1e-9,
                "{call} {m}: ratio {got}, geometric mean of {rs:?} is {want}"
            );
        }
    }
}

/// TLS-76 (replaces TLS-65's stop on a loaded machine). Admission waits on the
/// host's pressure (avg60); the label comes from the stall share this container's
/// own tasks saw over each timed block (`some total=`). Three cases, from
/// hand-written PSI files:
/// - the host stays at 70 % for the whole wait: the run goes ahead (never
///   skipped, never exit 2), the verdict says "UNDER LOAD" naming both passes,
///   speed.json lists them, and cdo-gate's summary shows it on the speed row;
/// - the host is calm but a writer thread grows the container's stall total at
///   ~80 % of wall time: the label names the blocks whose share passed 25 %
///   (reviews r1, Fable and sol: a pre-pass reading alone sees an idle cgroup);
/// - calm (both files flat at 1 %), with a 1-min load of 50 (TLS-65 refused
///   that): no label.
///
/// Mutations (2026-11-15): `wait_calm`'s timeout returning "not under load" ->
/// no label in case 1; `under_load_label` ignoring the stall shares -> no label
/// in case 2.
#[cfg(target_os = "linux")]
#[test]
fn speed_runs_under_load_and_says_so() {
    // 1. The host stays loaded.
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host");
    std::fs::write(&host, "some avg10=80.00 avg60=70.00 avg300=60.00 total=0\n").unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "50.0",
        &[],
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.to_str().unwrap()),
            ("CDO_SPEED_CALM_WAIT_S", "1"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
        ],
    );
    let verdict_of = |text: &str| -> String {
        text.lines()
            .rfind(|l| l.contains("cdo-speed: PASS") || l.contains("cdo-speed: FAIL"))
            .unwrap_or_else(|| panic!("a verdict line: {text}"))
            .to_string()
    };
    let verdict = verdict_of(&text);
    assert!(
        verdict.contains(
            "UNDER LOAD: host pressure above 25.0 % for 1 s before warm-up pass(es) 1, 2"
        ),
        "{text}"
    );
    assert!(code == Some(0) || code == Some(1), "{text}");
    assert!(text.contains("round 0"), "the warm-up ran: {text}");
    let json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("state-/out/speed.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        json["admitted_by_timeout"],
        serde_json::json!([1, 2]),
        "{json}"
    );
    assert_eq!(json["under_load"], true, "{json}");

    // cdo-gate's summary of such a run: the label is on the speed row.
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("speed.status"), "0 600\n").unwrap();
    std::fs::write(logs.join("speed.log"), text.as_bytes()).unwrap();
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(format!("--summary={}", logs.display()))
        .output()
        .unwrap();
    let summary = String::from_utf8_lossy(&out.stdout);
    let speed_row = summary
        .lines()
        .find(|l| l.starts_with("cdo-gate:   speed "))
        .unwrap_or_else(|| panic!("a speed row: {summary}"));
    assert!(speed_row.contains("UNDER LOAD"), "{speed_row}");

    // 2. The host is calm; this container's own tasks stall ~80 % of the time.
    let stalled = tempfile::tempdir().unwrap();
    let own = stalled.path().join("own");
    std::fs::write(&own, "some avg10=1.00 avg60=1.00 avg300=1.00 total=0\n").unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (own, stop) = (own.clone(), stop.clone());
        std::thread::spawn(move || {
            // TLS-171: 10 s of stall added per write, not 0.8 x the elapsed time:
            // any block spanning one write (a warm-up pass spans many) reads far
            // over 25 %, however long a loaded host makes the block or the writes.
            let mut us: u64 = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                us += 10_000_000;
                let tmp = own.with_extension("tmp");
                std::fs::write(
                    &tmp,
                    format!("some avg10=1.00 avg60=1.00 avg300=1.00 total={us}\n"),
                )
                .unwrap();
                std::fs::rename(&tmp, &own).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        })
    };
    let (_, text) = speed_with_stub(
        stalled.path(),
        "50.0",
        &[],
        &[("CDO_SPEED_PRESSURE_FILE", own.to_str().unwrap())],
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
    let verdict = verdict_of(&text);
    assert!(
        // The warm-up passes only: the stub's rounds may end between two writer
        // updates (20 ms) and read 0 % (review r2, sol).
        verdict.contains("UNDER LOAD: stall share above 25.0 % in warm-up 1, warm-up 2"),
        "{text}"
    );
    assert!(!verdict.contains("host pressure"), "{verdict}");

    // 3. Calm (1 %), with the same 1-min load of 50: no label.
    let calm = tempfile::tempdir().unwrap();
    let (_, text) = speed_with_stub(calm.path(), "50.0", &[], &[]);
    assert!(!text.contains("UNDER LOAD"), "{text}");
    assert!(
        text.contains("cdo-speed: PASS") || text.contains("cdo-speed: FAIL"),
        "{text}"
    );
}

/// ⟨TLS-311⟩ Writes `text` to `path` whole: a temp file renamed in, so a
/// reader never sees half of it.
#[cfg(target_os = "linux")]
fn write_whole(path: &std::path::Path, text: &str) {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

/// ⟨TLS-311⟩ A stand-in thermal zone `root/thermal_zone<n>` of `kind` whose
/// `temp` reads `temp` (millidegrees, or any text), each file written whole.
#[cfg(target_os = "linux")]
fn thermal_zone(root: &std::path::Path, n: u32, kind: &str, temp: &str) {
    let zone = root.join(format!("thermal_zone{n}"));
    std::fs::create_dir_all(&zone).unwrap();
    write_whole(&zone.join("type"), &format!("{kind}\n"));
    write_whole(&zone.join("temp"), &format!("{temp}\n"));
}

/// ⟨TLS-311⟩ Steps a stand-in zone on cdo-speed's own reads, never on a clock:
/// `step(n)` runs after the n-th read of `zone/temp` closes (inotify
/// IN_CLOSE_NOWRITE, watched before this returns, so no read is missed), until
/// it returns false or `stop` is set.
#[cfg(target_os = "linux")]
fn on_temp_reads(
    zone: &std::path::Path,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    step: impl FnMut(usize) -> bool + Send + 'static,
) -> std::thread::JoinHandle<()> {
    on_reads(zone, "temp", stop, step)
}

/// ⟨TLS-311 r2⟩ [`on_temp_reads`] for the zone's file `file`.
#[cfg(target_os = "linux")]
fn on_reads(
    zone: &std::path::Path,
    file: &'static str,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mut step: impl FnMut(usize) -> bool + Send + 'static,
) -> std::thread::JoinHandle<()> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: plain inotify calls on a descriptor this function owns.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0, "inotify_init1");
    let c = std::ffi::CString::new(zone.as_os_str().as_bytes()).unwrap();
    assert!(
        unsafe { libc::inotify_add_watch(fd, c.as_ptr(), libc::IN_CLOSE_NOWRITE) } >= 0,
        "inotify_add_watch {zone:?}"
    );
    std::thread::spawn(move || {
        let (mut n, mut buf) = (0, [0u8; 4096]);
        'watch: while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let r = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if r <= 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            // Each event: wd, mask, cookie, len (4 bytes each), then `len` bytes of name.
            let mut off = 0;
            while off < r as usize {
                let len = u32::from_ne_bytes(buf[off + 12..off + 16].try_into().unwrap()) as usize;
                let name = &buf[off + 16..off + 16 + len];
                off += 16 + len;
                if name.split(|b| *b == 0).next() == Some(file.as_bytes()) {
                    n += 1;
                    if !step(n) {
                        break 'watch;
                    }
                }
            }
        }
        unsafe { libc::close(fd) };
    })
}

/// ⟨TLS-311⟩ cdo-speed waits before each timed block until the ACPI zone
/// (picked by its `type`, acpitz) is below CDO_SPEED_COOL_C (80 C):
/// 1. a zone at 95 C that cools to 70 C only once cdo-speed has read it: the
///    first pass starts only after it read 70 C (its wait logged before
///    `round 0`), with no HOT label;
/// 2. the acpitz zone is thermal_zone3 at 70 C, thermal_zone0 another kind at
///    99 C: no wait, no HOT.
///
/// Proofs in /work/.al-sem/tools-notes/tls311/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_waits_for_a_cool_machine() {
    // 1. Hot, then cool after the first read.
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "acpitz", "95000");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cooler = {
        let temp = zones.join("thermal_zone0/temp");
        on_temp_reads(&zones.join("thermal_zone0"), stop.clone(), move |_| {
            write_whole(&temp, "70000\n");
            false
        })
    };
    let (_, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "600"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
        ],
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    cooler.join().unwrap();
    let waited = text
        .find("warm-up 1: acpitz 95.0 C at the start, 70.0 C after ")
        .unwrap_or_else(|| panic!("the wait for 70 C: {text}"));
    let pass = text
        .find("round 0, warm-up 1 of 2")
        .unwrap_or_else(|| panic!("the first pass: {text}"));
    assert!(
        waited < pass,
        "the pass started before the zone cooled: {text}"
    );
    assert!(!speed_verdict(&text).contains("HOT"), "{text}");
    let json = speed_json(dir.path());
    let first = &json["cool_waits"][0];
    assert_eq!(first["block"], "warm-up 1", "{json}");
    assert_eq!(first["end_c"], 70.0, "{json}");
    assert_eq!(first["hot"], false, "{json}");
    assert!(first["waited_s"].as_f64().unwrap() >= 0.2, "{json}");
    assert_eq!(json["hot"], serde_json::json!([]), "{json}");

    // 2. The acpitz zone is not zone 0.
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "x86_pkg_temp", "99000");
    thermal_zone(&zones, 3, "acpitz", "70000");
    let (_, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "1"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
        ],
    );
    // r2 (sol): the selected reading and no wait, not a log's "after 0 s".
    let json = speed_json(dir.path());
    let first = &json["cool_waits"][0];
    assert_eq!(first["start_c"], 70.0, "{json}");
    assert_eq!(first["end_c"], 70.0, "{json}");
    assert!(!text.contains("waiting (up to"), "{text}");
    assert!(!speed_verdict(&text).contains("HOT"), "{text}");
}

/// ⟨TLS-311⟩ A zone that stays at 95 C past CDO_SPEED_COOL_WAIT_S (1 s): each
/// timed block (both warm-up passes and the round) waits out the cap, runs
/// anyway, and the verdict line and speed.json say HOT with the temperature
/// reached; the limits judge it as ever.
#[cfg(target_os = "linux")]
#[test]
fn speed_runs_hot_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "acpitz", "95000");
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "1"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
            // TLS-312: the waits' HOT only (the watch's own label has its tests).
            ("CDO_SPEED_HEAT_WATCH", "off"),
        ],
    );
    assert!(code == Some(0) || code == Some(1), "{text}");
    assert!(text.contains("round 0"), "the warm-up ran: {text}");
    assert!(
        speed_verdict(&text).contains(
            "HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C), warm-up 2 (95.0 C), \
             round 1 (95.0 C)"
        ),
        "{text}"
    );
    let json = speed_json(dir.path());
    assert_eq!(
        json["hot"],
        serde_json::json!([
            {"block": "warm-up 1", "acpitz_c": 95.0},
            {"block": "warm-up 2", "acpitz_c": 95.0},
            {"block": "round 1", "acpitz_c": 95.0},
        ]),
        "{json}"
    );
    // The cap elapsed before each block ran.
    for w in json["cool_waits"].as_array().unwrap() {
        assert!(w["waited_s"].as_f64().unwrap() >= 1.0, "{json}");
    }
}

/// ⟨TLS-311⟩ The zone is read once more as a pass's timing starts, after the
/// pressure wait: cool (70 C) for the heat wait, it reads 95 C when the host
/// calms, so the pass is HOT with that reading. The steps follow cdo-speed's own
/// reads: the host stays loaded until the zone has turned hot.
#[cfg(target_os = "linux")]
#[test]
fn speed_rechecks_heat_as_the_timing_starts() {
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "acpitz", "70000");
    let host = dir.path().join("host");
    write_whole(&host, "some avg10=80.00 avg60=70.00 avg300=60.00 total=0\n");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let heater = {
        let (temp, host) = (zones.join("thermal_zone0/temp"), host.clone());
        on_temp_reads(&zones.join("thermal_zone0"), stop.clone(), move |_| {
            write_whole(&temp, "95000\n");
            write_whole(&host, "some avg10=1.00 avg60=1.00 avg300=1.00 total=0\n");
            false
        })
    };
    let (_, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "0.5"),
            ("CDO_SPEED_CALM_WAIT_S", "600"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
        ],
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    heater.join().unwrap();
    let json = speed_json(dir.path());
    let first = &json["cool_waits"][0];
    assert_eq!(first["end_c"], 70.0, "{json}");
    assert_eq!(first["admit_c"], 95.0, "{json}");
    assert_eq!(first["hot"], true, "{json}");
    assert!(
        speed_verdict(&text).contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)"),
        "{text}"
    );
}

/// ⟨TLS-311⟩ A zone lost mid-wait (removed after cdo-speed's first read, at
/// 95 C): its last hot reading is kept until it is seen cool, so the block waits
/// out the cap and is HOT with it; a note says the zone went. Twice: the zone
/// alone, and (r2, sol) beside a cooler zone at 70 C, which must not take over.
#[cfg(target_os = "linux")]
#[test]
fn speed_keeps_the_last_reading_of_a_lost_zone() {
    for others in [&[][..], &["70000"][..]] {
        let dir = tempfile::tempdir().unwrap();
        let zones = dir.path().join("thermal");
        thermal_zone(&zones, 0, "acpitz", "95000");
        for (n, t) in others.iter().enumerate() {
            thermal_zone(&zones, n as u32 + 1, "acpitz", t);
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let remover = {
            let zone = zones.join("thermal_zone0");
            on_temp_reads(&zone.clone(), stop.clone(), move |_| {
                std::fs::remove_dir_all(&zone).unwrap();
                false
            })
        };
        let (_, text) = speed_with_stub(
            dir.path(),
            "1.0",
            &[],
            &[
                ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
                ("CDO_SPEED_COOL_WAIT_S", "1"),
                ("CDO_SPEED_CALM_POLL_S", "0.2"),
            ],
        );
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        remover.join().unwrap();
        let json = speed_json(dir.path());
        let first = &json["cool_waits"][0];
        assert_eq!(first["start_c"], 95.0, "{others:?}: {json}");
        assert_eq!(first["end_c"], 95.0, "{others:?}: {json}");
        assert_eq!(first["hot"], true, "{others:?}: {json}");
        assert!(
            json["heat_note"]
                .as_str()
                .is_some_and(|n| n.contains("became unreadable")),
            "{others:?}: {json}"
        );
        assert!(
            speed_verdict(&text)
                .contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)"),
            "{others:?}: {text}"
        );
    }
}

/// ⟨TLS-311 r2, sol⟩ The admission sample is taken even when the heat wait
/// read no zone: the only zone is no acpitz (a heat wait with no reading), and
/// once cdo-speed has read its type the zone turns acpitz at 95 C, then the host
/// calms; the pass is HOT with the 95 C read as its timing starts.
#[cfg(target_os = "linux")]
#[test]
fn speed_takes_the_admission_sample_after_no_reading() {
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "x86_pkg_temp", "95000");
    let host = dir.path().join("host");
    write_whole(&host, "some avg10=80.00 avg60=70.00 avg300=60.00 total=0\n");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sensor = {
        let (kind, host) = (zones.join("thermal_zone0/type"), host.clone());
        on_reads(
            &zones.join("thermal_zone0"),
            "type",
            stop.clone(),
            move |_| {
                write_whole(&kind, "acpitz\n");
                write_whole(&host, "some avg10=1.00 avg60=1.00 avg300=1.00 total=0\n");
                false
            },
        )
    };
    let (_, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "0.5"),
            ("CDO_SPEED_CALM_WAIT_S", "600"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
        ],
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    sensor.join().unwrap();
    let json = speed_json(dir.path());
    let first = &json["cool_waits"][0];
    assert!(
        first.get("start_c").is_none(),
        "precondition: no reading in the wait: {json}"
    );
    assert_eq!(first["admit_c"], 95.0, "{json}");
    assert_eq!(first["hot"], true, "{json}");
    assert!(
        speed_verdict(&text).contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)"),
        "{text}"
    );
}

/// ⟨TLS-311 r2, sol⟩ Zone files that are not regular text never hang or stop
/// the read: an acpitz zone whose `temp` is a FIFO (no writer: a blocking read
/// would wait for ever) and a zone whose `type` is not UTF-8 are skipped and
/// noted; the good zone (70 C) is read, with no wait. Under a 120 s limit.
#[cfg(target_os = "linux")]
#[test]
fn speed_skips_zone_files_that_are_not_regular_text() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    let fifo_zone = zones.join("thermal_zone0");
    std::fs::create_dir_all(&fifo_zone).unwrap();
    write_whole(&fifo_zone.join("type"), "acpitz\n");
    let fifo = std::ffi::CString::new(fifo_zone.join("temp").as_os_str().as_bytes()).unwrap();
    // SAFETY: mkfifo on a path this test owns.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0, "mkfifo");
    let bad_type = zones.join("thermal_zone1");
    std::fs::create_dir_all(&bad_type).unwrap();
    std::fs::write(bad_type.join("type"), b"\xff\xfeacpitz\n").unwrap();
    write_whole(&bad_type.join("temp"), "95000\n");
    thermal_zone(&zones, 2, "acpitz", "70000");
    let (tx, rx) = std::sync::mpsc::channel();
    let d = dir.path().to_path_buf();
    let z = zones.clone();
    std::thread::spawn(move || {
        let r = speed_with_stub(
            &d,
            "1.0",
            &[],
            &[
                ("CDO_SPEED_THERMAL_DIR", z.to_str().unwrap()),
                ("CDO_SPEED_COOL_WAIT_S", "2"),
                ("CDO_SPEED_CALM_POLL_S", "0.2"),
            ],
        );
        let _ = tx.send(r);
    });
    let (_, text) = rx
        .recv_timeout(std::time::Duration::from_secs(120))
        .expect("cdo-speed hung on a zone file that is not a regular file");
    assert!(!text.contains("waiting (up to"), "{text}");
    let json = speed_json(dir.path());
    assert_eq!(json["cool_waits"][0]["end_c"], 70.0, "{json}");
    let note = json["heat_note"].as_str().unwrap_or_default();
    assert!(note.contains("is not a regular file"), "{json}");
    assert!(
        note.contains("type not readable (UnicodeDecodeError: "),
        "{json}"
    );
}

/// ⟨TLS-311 r2, sol⟩ A stop after a hot block says HOT on a `cdo-speed: CANNOT
/// RUN` line, which cdo-gate's summary quotes on its speed row, and writes the
/// heat record: head's server refusing `initialize` (a string SystemExit) and
/// answering it with a line that is not JSON (a JSONDecodeError, a traceback
/// before).
#[cfg(target_os = "linux")]
#[test]
fn speed_says_hot_when_it_cannot_run() {
    for (knob, why) in [
        ("STUB_INIT_FAIL_HEAD", "initialize failed"),
        (
            "STUB_BAD_REPLY_HEAD",
            "the MCP exchange broke (JSONDecodeError",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let zones = dir.path().join("thermal");
        thermal_zone(&zones, 0, "acpitz", "95000");
        let (code, text) = speed_with_stub(
            dir.path(),
            "1.0",
            &[],
            &[
                (knob, "1"),
                ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
                ("CDO_SPEED_COOL_WAIT_S", "0.5"),
                ("CDO_SPEED_CALM_POLL_S", "0.2"),
            ],
        );
        assert_eq!(code, Some(2), "{knob}: {text}");
        assert!(text.contains(why), "{knob}: {text}");
        assert!(!text.contains("Traceback"), "{knob}: {text}");
        let hot = "HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)";
        assert!(
            text.lines()
                .any(|l| l.starts_with("cdo-speed: CANNOT RUN") && l.contains(hot)),
            "{knob}: {text}"
        );
        let json = speed_json(dir.path());
        assert_eq!(json["verdict"], "CANNOT RUN", "{knob}: {json}");
        assert_eq!(json["hot"][0]["acpitz_c"], 95.0, "{knob}: {json}");

        let logs = dir.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("speed.status"), "2 600\n").unwrap();
        std::fs::write(logs.join("speed.log"), text.as_bytes()).unwrap();
        let out = crate::clean_env::command("bash")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .arg(format!("--summary={}", logs.display()))
            .output()
            .unwrap();
        let summary = String::from_utf8_lossy(&out.stdout);
        let speed_row = summary
            .lines()
            .find(|l| l.starts_with("cdo-gate:   speed "))
            .unwrap_or_else(|| panic!("a speed row: {summary}"));
        assert!(speed_row.contains(hot), "{knob}: {speed_row}");
    }
}

/// ⟨TLS-311⟩ A call that fails after a hot pass: the FAIL line still says HOT,
/// and a short speed.json records it (none was written on a failed call before).
/// The real `alsem` on an empty workspace fails the first timed call.
#[cfg(target_os = "linux")]
#[test]
fn speed_says_hot_on_a_failed_call() {
    let ws = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let zones = out.path().join("thermal");
    thermal_zone(&zones, 0, "acpitz", "95000");
    let exe = env!("CARGO_BIN_EXE_alsem");
    let run = private_slot(&mut crate::clean_env::command("python3"), out.path())
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(ws.path())
        .args(["--base-exe", exe, "--head-exe", exe, "--out"])
        .arg(out.path().join("run"))
        .env("ALSEM_SPEED_CACHE", out.path().join("cache"))
        .env("CDO_SPEED_CALM_PRESSURE", "100")
        .env("CDO_SPEED_HOST_PRESSURE_FILE", "/dev/null")
        .env("CDO_SPEED_THERMAL_DIR", &zones)
        .env("CDO_SPEED_COOL_WAIT_S", "0.5")
        .env("CDO_SPEED_CALM_POLL_S", "0.2")
        // TLS-312: the waits' HOT only (the watch's own label has its tests).
        .env("CDO_SPEED_HEAT_WATCH", "off")
        .output()
        .expect("spawn python3 scripts/cdo-speed");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.status.code(), Some(1), "{text}");
    assert!(
        text.lines().any(|l| l.starts_with("cdo-speed: FAIL")
            && l.contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)")),
        "{text}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.path().join("run/speed.json")).unwrap())
            .unwrap();
    assert_eq!(json["verdict"], "FAIL", "{json}");
    assert_eq!(
        json["hot"],
        serde_json::json!([{"block": "warm-up 1", "acpitz_c": 95.0}]),
        "{json}"
    );
}

/// ⟨TLS-311⟩ No readable zone: no wait, and one note in the log and in
/// speed.json. A missing or broken sensor never blocks a gate. Cases:
/// - no zone folder at all;
/// - only acpitz zones that cannot be a reading: -5 C, a 400-digit number (an
///   OverflowError in the division) and text;
/// - `clean_env`'s own default (no override): its no-zone folder, so no test
///   reads the host's zones (the tripwire for that line);
/// - and a broken zone beside a good one (200 C and 70 C): the good one is read,
///   the broken one noted, no wait.
#[cfg(target_os = "linux")]
#[test]
fn speed_heat_not_readable_is_not_waited_for() {
    let huge = "9".repeat(400);
    let bad: [&[&str]; 3] = [&[], &["-5000", &huge, "hot"], &[]];
    for (case, temps) in bad.iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let zones = dir.path().join("thermal");
        for (n, t) in temps.iter().enumerate() {
            thermal_zone(&zones, n as u32, "acpitz", t);
        }
        let mut env = vec![
            ("CDO_SPEED_COOL_WAIT_S", "2"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
            // TLS-312: the waits' records only (no `during`).
            ("CDO_SPEED_HEAT_WATCH", "off"),
        ];
        if case < 2 {
            env.push(("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()));
        }
        let (_, text) = speed_with_stub(dir.path(), "1.0", &[], &env);
        assert!(!text.contains("waiting (up to"), "case {case}: {text}");
        assert!(!speed_verdict(&text).contains("HOT"), "case {case}: {text}");
        assert_eq!(
            text.matches("heat not checked").count(),
            1,
            "case {case}: {text}"
        );
        let json = speed_json(dir.path());
        let note = json["heat_note"].as_str().unwrap_or_default();
        assert!(note.contains("heat not checked"), "case {case}: {json}");
        if case == 1 {
            assert_eq!(note.matches("not a plausible reading").count(), 1, "{json}");
            assert_eq!(note.matches("temp not readable").count(), 2, "{json}");
        }
        if case == 2 {
            assert!(
                note.contains(crate::clean_env::NO_HOST_THERMAL_DIR),
                "not clean_env's no-zone folder: {json}"
            );
        }
        assert_eq!(
            json["cool_waits"],
            serde_json::json!([
                {"block": "warm-up 1"},
                {"block": "warm-up 2"},
                {"block": "round 1"},
            ]),
            "case {case}: {json}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "acpitz", "200000");
    thermal_zone(&zones, 1, "acpitz", "70000");
    let (_, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "2"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
        ],
    );
    assert!(!text.contains("waiting (up to"), "{text}");
    let json = speed_json(dir.path());
    assert_eq!(json["cool_waits"][0]["end_c"], 70.0, "{json}");
    assert!(
        json["heat_note"]
            .as_str()
            .is_some_and(|n| n.contains("200 C is not a plausible reading")),
        "{json}"
    );
}

/// ⟨TLS-311⟩ The heat wait's settings are gate settings (GATE_ENV_NAMES), and
/// its stand-in zone folder is a declared test hook, which land refuses.
#[test]
fn speed_cool_settings_are_gate_env_names() {
    let src =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/gate-env")).unwrap();
    let names = src
        .split_once("\nGATE_ENV_NAMES = (")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(names, _)| names)
        .expect("GATE_ENV_NAMES in scripts/gate-env");
    for n in ["CDO_SPEED_COOL_C", "CDO_SPEED_COOL_WAIT_S"] {
        assert!(names.contains(&format!("\"{n}\"")), "{n} not in {names}");
    }
    let out = crate::clean_env::command("python3")
        .args([
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/gate-env"),
            "--test-hooks",
        ])
        .output()
        .unwrap();
    let hooks = String::from_utf8_lossy(&out.stdout);
    assert!(
        hooks
            .split_whitespace()
            .any(|w| w == "CDO_SPEED_THERMAL_DIR"),
        "{hooks}"
    );
}

/// ⟨TLS-311⟩ `cdo-speed` on a workspace that does not exist, with `env`;
/// (exit code, stdout + stderr). Every refusal tested here comes first.
#[cfg(target_os = "linux")]
fn speed_refusal(env: &[(&str, &str)], remove: &[&str]) -> (Option<i32>, String) {
    let mut cmd = crate::clean_env::command("python3");
    cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .args(["/dev/null/no-workspace", "--build-only"]);
    for (k, v) in env {
        cmd.env(k, v);
    }
    for k in remove {
        cmd.env_remove(k);
    }
    let out = crate::on_host(&mut cmd, "x86_64")
        .output()
        .expect("spawn python3 scripts/cdo-speed");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code(), text)
}

/// ⟨TLS-311⟩ The heat settings are checked on every run, `--build-only`
/// included: a bound outside 40-100 C or a cap outside 0-3600 s, a non-number,
/// nan or inf refuses with exit 2 and names the setting (nan once switched the
/// wait and the label off; inf held the slot without end; text crashed). Values
/// in range go on (to the missing workspace).
#[cfg(target_os = "linux")]
#[test]
fn speed_refuses_bad_heat_settings() {
    for (name, value, range) in [
        ("CDO_SPEED_COOL_C", "nan", "40 to 100"),
        ("CDO_SPEED_COOL_C", "inf", "40 to 100"),
        ("CDO_SPEED_COOL_C", "hot", "40 to 100"),
        ("CDO_SPEED_COOL_C", "39.9", "40 to 100"),
        ("CDO_SPEED_COOL_C", "101", "40 to 100"),
        ("CDO_SPEED_COOL_WAIT_S", "inf", "0 to 3600"),
        ("CDO_SPEED_COOL_WAIT_S", "-1", "0 to 3600"),
        ("CDO_SPEED_COOL_WAIT_S", "3601", "0 to 3600"),
        ("CDO_SPEED_COOL_WAIT_S", "", "0 to 3600"),
    ] {
        let (code, text) = speed_refusal(&[(name, value)], &[]);
        assert_eq!(code, Some(2), "{name}={value}: {text}");
        assert!(
            text.contains(&format!(
                "cdo-speed: REFUSED: {name} ('{value}') must be a number from {range}"
            )),
            "{name}={value}: {text}"
        );
        assert!(!text.contains("Traceback"), "{text}");
    }
    for (name, value) in [
        ("CDO_SPEED_COOL_C", "40"),
        ("CDO_SPEED_COOL_C", "100"),
        ("CDO_SPEED_COOL_WAIT_S", "0"),
        ("CDO_SPEED_COOL_WAIT_S", "3600"),
    ] {
        let (code, text) = speed_refusal(&[(name, value)], &[]);
        assert_eq!(code, Some(2), "{name}={value}: {text}");
        assert!(!text.contains("REFUSED"), "{name}={value}: {text}");
        assert!(text.contains("no workspace at"), "{name}={value}: {text}");
    }
}

/// ⟨TLS-311⟩ cdo-speed itself refuses a stand-in zone folder outside a test
/// (defence in depth: an older land's hook list lacks it): with
/// CDO_SPEED_THERMAL_DIR set and no live test mark (CDO_SLOT_TEST_KEEPER_OWNER,
/// which `clean_env` sets), exit 2; with the mark, it goes on.
#[cfg(target_os = "linux")]
#[test]
fn speed_refuses_a_thermal_hook_outside_a_test() {
    let (code, text) = speed_refusal(&[], &["CDO_SLOT_TEST_KEEPER_OWNER"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("cdo-speed: REFUSED: CDO_SPEED_THERMAL_DIR is a test hook"),
        "{text}"
    );
    // ⟨TLS-312 r1, Fable M1⟩ A stop with no heat reading (no zone, the watch off)
    // and a non-default bound prints no CANNOT RUN line: the bound alone is no heat.
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("STUB_INIT_FAIL_HEAD", "1"),
            ("CDO_SPEED_COOL_C", "90"),
            ("CDO_SPEED_HEAT_WATCH", "off"),
        ],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("initialize failed"), "{text}");
    assert!(!text.contains("CANNOT RUN"), "{text}");
    // A mark naming no live process (a pid above Linux's highest) is no test.
    let (code, text) = speed_refusal(&[("CDO_SLOT_TEST_KEEPER_OWNER", "4194305.1")], &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("REFUSED: CDO_SPEED_THERMAL_DIR"), "{text}");
    let (code, text) = speed_refusal(&[], &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(!text.contains("REFUSED"), "{text}");
    assert!(text.contains("no workspace at"), "{text}");
    // ⟨TLS-312⟩ The heat watch's hooks too: any could switch the watch off (or
    // change what it sees), so no gate (cdo-gate, land) runs with one. Each alone,
    // with no mark: refused, named; with the mark: on to the workspace.
    for (name, value) in [
        ("CDO_SPEED_HEAT_WATCH", "off"),
        ("CDO_SPEED_HEAT_SAMPLE_S", "0.1"),
        ("CDO_SPEED_PKG_VOID_S", "0.5"),
        ("CDO_SPEED_THERMAL_READ_HANG", "temp@2"),
        ("CDO_SPEED_TEST_BARRIERS", "/tmp:ready:warm-up 1"),
    ] {
        let (code, text) = speed_refusal(
            &[(name, value)],
            &["CDO_SLOT_TEST_KEEPER_OWNER", "CDO_SPEED_THERMAL_DIR"],
        );
        assert_eq!(code, Some(2), "{name}: {text}");
        assert!(
            text.contains(&format!("cdo-speed: REFUSED: {name} is a test hook")),
            "{name}: {text}"
        );
        let (code, text) = speed_refusal(&[(name, value)], &[]);
        assert_eq!(code, Some(2), "{name}: {text}");
        assert!(!text.contains("REFUSED"), "{name}: {text}");
    }
}

/// ⟨TLS-312⟩ The watch's A/A mode (`--aa-heat-watch`) is no gate: it refuses a
/// run whose two sides are not one binary (a copy with one byte more), or whose
/// calls are not fixed (no `--rounds 3 --max-rounds 3 --warm-samples 2`); with
/// both, it goes on (here to the missing workspace).
#[cfg(target_os = "linux")]
#[test]
fn speed_aa_mode_needs_one_binary_and_fixed_calls() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::write(&a, "#!/bin/sh\n").unwrap();
    std::fs::write(&b, "#!/bin/sh\n#\n").unwrap();
    let fixed = ["--rounds", "3", "--max-rounds", "3", "--warm-samples", "2"];
    let run = |exes: [&std::path::Path; 2], extra: &[&str]| {
        let mut cmd = crate::clean_env::command("python3");
        let out = crate::on_host(&mut cmd, "x86_64")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-speed"))
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .args([
                "/dev/null/no-workspace",
                "--build-only",
                "--aa-heat-watch",
                "on",
            ])
            .arg("--base-exe")
            .arg(exes[0])
            .arg("--head-exe")
            .arg(exes[1])
            .args(extra)
            .env("ALSEM_SPEED_CACHE", dir.path().join("cache"))
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
        )
    };
    let (code, text) = run([&a, &b], &fixed);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("REFUSED: --aa-heat-watch needs one prebuilt binary"),
        "{text}"
    );
    let (code, text) = run([&a, &a], &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("REFUSED: --aa-heat-watch needs --rounds 3"),
        "{text}"
    );
    let (code, text) = run([&a, &a], &fixed);
    assert_eq!(code, Some(2), "{text}");
    assert!(!text.contains("REFUSED"), "{text}");
    assert!(text.contains("no workspace at"), "{text}");
}

/// ⟨TLS-312⟩ Waits (up to 600 s: a wait limit under load, as the stub
/// helper's, TLS-171/172) until `path` exists.
#[cfg(target_os = "linux")]
fn wait_file(path: &std::path::Path) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(600);
    while !path.exists() {
        assert!(std::time::Instant::now() < end, "no {path:?} within 600 s");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// ⟨TLS-312⟩ Releases cdo-speed's barrier `point` (CDO_SPEED_TEST_BARRIERS)
/// once it is reached, with `clock` (the injected clock: S for `ready:`, E for
/// `end:`, `t0 [t1]` for every read of a `sample:`; empty: the real clock). A
/// sample's release returns once its sweep is in (`.done`).
#[cfg(target_os = "linux")]
fn barrier_go(bar: &std::path::Path, point: &str, clock: &str) {
    wait_file(&bar.join(format!("{point}.reached")));
    write_whole(&bar.join(format!("{point}.go")), clock);
    if point.starts_with("sample:") {
        wait_file(&bar.join(format!("{point}.done")));
    }
}

/// ⟨TLS-312⟩ Sets stand-in zone `n`'s reading whole, and reads it back before
/// any barrier is released on it.
#[cfg(target_os = "linux")]
fn set_temp(zones: &std::path::Path, n: u32, temp: &str) {
    let path = zones.join(format!("thermal_zone{n}/temp"));
    write_whole(&path, &format!("{temp}\n"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{temp}\n"));
}

/// ⟨TLS-312⟩ A stub cdo-speed run with stand-in zones `zones` (number, type,
/// millidegrees), the barriers `points` listed, the watch's poll at 3600 s (only
/// released samples happen) and no heat wait, plus `env` and `extra` arguments;
/// `drive(barrier folder, zones folder)` runs beside it. (exit code, output,
/// speed.json).
#[cfg(target_os = "linux")]
fn watch_run(
    zones: &[(u32, &str, &str)],
    points: &[&str],
    env: &[(&str, &str)],
    extra: &[&str],
    drive: impl FnOnce(&std::path::Path, &std::path::Path),
) -> (Option<i32>, String, serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    watch_run_in(dir.path(), zones, points, env, extra, drive)
}

/// ⟨TLS-312⟩ `watch_run` in the caller's folder `dir` (kept after the run).
#[cfg(target_os = "linux")]
fn watch_run_in(
    dir: &std::path::Path,
    zones: &[(u32, &str, &str)],
    points: &[&str],
    env: &[(&str, &str)],
    extra: &[&str],
    drive: impl FnOnce(&std::path::Path, &std::path::Path),
) -> (Option<i32>, String, serde_json::Value) {
    let zdir = dir.join("thermal");
    std::fs::create_dir_all(&zdir).unwrap();
    for (n, kind, t) in zones {
        thermal_zone(&zdir, *n, kind, t);
    }
    let bar = dir.join("barriers");
    std::fs::create_dir_all(&bar).unwrap();
    let mut all: Vec<(String, String)> = vec![
        ("CDO_SPEED_THERMAL_DIR".into(), zdir.display().to_string()),
        (
            "CDO_SPEED_TEST_BARRIERS".into(),
            format!("{}:{}", bar.display(), points.join(",")),
        ),
        ("CDO_SPEED_HEAT_SAMPLE_S".into(), "3600".into()),
        ("CDO_SPEED_COOL_WAIT_S".into(), "0".into()),
        ("CDO_SPEED_CALM_POLL_S".into(), "0.2".into()),
    ];
    all.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
    let state = dir.join(format!("state-{}/out/speed.json", extra.join("-")));
    let d = dir.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let env: Vec<(&str, &str)> = all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let ex: Vec<&str> = extra.iter().map(|s| s.as_str()).collect();
        let _ = tx.send(speed_with_stub(&d, "1.0", &ex, &env));
    });
    drive(&bar, &zdir);
    let (code, text) = rx
        .recv_timeout(std::time::Duration::from_secs(1200))
        .expect("cdo-speed did not end within 1200 s");
    let json = std::fs::read_to_string(&state)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::Value::Null);
    (code, text, json)
}

/// ⟨TLS-312⟩ The line of `text` that starts with `prefix`, or "".
#[cfg(target_os = "linux")]
fn line_with(text: &str, prefix: &str) -> String {
    text.lines()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_default()
        .to_string()
}

/// ⟨TLS-312⟩ The heat watch voids a run whose acpitz reaches 100 C INSIDE a
/// timed block (barriers, an injected clock: S 0, the sample at 1, E 5):
/// - warm-up 1's watch reads 100.000 C: exit 66, `cdo-speed: VOID: heat ...
///   during warm-up 1`, speed.json `verdict: "VOID"`, `heat_void`, a `void`
///   entry of source heat, the block's `during` max;
/// - 99.999 C: no VOID (exit 0), the max recorded, HOT (at or above 80 C);
/// - only round 1 hot (the warm-ups unread): VOID during round 1.
///
/// Proofs in /work/.al-sem/tools-notes/tls312/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_voids_when_acpitz_reaches_100_during_a_block() {
    let block = |b: &'static str, temp: &'static str| {
        let points = [
            format!("ready:{b}"),
            format!("sample:{b}:1"),
            format!("end:{b}"),
        ];
        std::thread::spawn(move || {
            let p: Vec<&str> = points.iter().map(|s| s.as_str()).collect();
            watch_run(&[(0, "acpitz", "70000")], &p, &[], &[], |bar, z| {
                barrier_go(bar, &points[0], "0");
                set_temp(z, 0, temp);
                barrier_go(bar, &points[1], "1");
                set_temp(z, 0, "70000");
                barrier_go(bar, &points[2], "5");
            })
        })
    };
    let runs = [
        block("warm-up 1", "100000"),
        block("warm-up 1", "99999"),
        block("round 1", "100000"),
    ];
    let [a, b, c] = runs.map(|h| h.join().unwrap());

    let (code, text, json) = a;
    assert_eq!(code, Some(66), "{text}");
    let void = line_with(&text, "cdo-speed: VOID: heat (nominal 3600 s polling): ");
    assert!(
        void.contains("acpitz reached 100.0 C during warm-up 1: nothing is judged; re-run"),
        "{text}"
    );
    assert_eq!(json["verdict"], "VOID", "{json}");
    assert_eq!(json["heat_void"][0]["block"], "warm-up 1", "{json}");
    assert!(
        json["void"]
            .as_array()
            .is_some_and(|v| v.iter().any(|e| e["source"] == "heat")),
        "{json}"
    );
    assert_eq!(
        json["cool_waits"][0]["during"]["acpitz_max_c"], 100.0,
        "{json}"
    );

    let (code, text, json) = b;
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("cdo-speed: VOID"), "{text}");
    assert_eq!(json["heat_void"], serde_json::json!([]), "{json}");
    assert_eq!(
        json["cool_waits"][0]["during"]["acpitz_max_c"], 99.999,
        "{json}"
    );
    assert!(
        speed_verdict(&text).contains("HOT: acpitz reached 99.999 C during warm-up 1"),
        "{text}"
    );
    // r1 (Fable I1, sol): an admission read is no coverage. warm-up 2 and round 1
    // were admitted (a fresh acpitz read each) but read nothing inside: said.
    assert!(
        speed_verdict(&text).contains("acpitz in warm-up 2, round 1: no reading inside the block"),
        "{text}"
    );

    let (code, text, json) = c;
    assert_eq!(code, Some(66), "{text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat").contains("acpitz reached 100.0 C during round 1"),
        "{text}"
    );
    assert_eq!(json["heat_void"][0]["block"], "round 1", "{json}");
    assert_eq!(
        json["cool_waits"][0]["during"]["acpitz_max_c"],
        serde_json::Value::Null,
        "{json}"
    );
}

/// ⟨TLS-312⟩ The package spell (a stand-in x86_pkg_temp zone, warm-up 1, an
/// injected clock; nominal poll 3 s, so a gap over 6 s breaks a spell; the
/// owner's 10 s). Each case its own run, in parallel; (readings as (millidegrees,
/// `t0 [t1]`), VOID?):
/// - sustained: 101 C at 1, 4, 7, then 100.001 C at 11.5 (10.5 s): VOID;
/// - 100.000 C at the same times: no spell (strictly above);
/// - conservative length: (1, 1.5) ... (11, 11.4): last t0 - first t1 = 9.5 s,
///   no VOID (last t1 - first t0 would be 10.4);
/// - two spans split by a cool reading (101 at 1, 3, 5; 90 at 6; 101 at 7, 9,
///   11): no VOID (10 s if not reset);
/// - the same split by an unreadable reading: no VOID;
/// - a gap: 101 at 1 and at 12: no VOID;
/// - the gap is next t1 - previous t0: (7, 7) then (12.5, 13.5) is 6.5 s, a break
///   (12.5 - 7 = 5.5 would not be): no VOID;
/// - no admission credit: admitted at 101 C, then 101 at 0.5 ... 10.2 (9.7 s):
///   no VOID (10.2 s counted from S);
/// - r1 (Fable I4), the limit itself: 101 at 1, 4, 7, 11 (exactly 10.0 s): VOID;
///   at 1, 4, 7, 10.999 (9.999 s): no VOID.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_package_spell_is_sampled_evidence() {
    // (name, admission millidegrees, readings, the VOID spell's seconds or None).
    type Case = (
        &'static str,
        &'static str,
        Vec<(&'static str, &'static str)>,
        Option<&'static str>,
    );
    let hot4 = |t: &'static str| vec![(t, "1"), (t, "4"), (t, "7"), (t, "11.5")];
    let mut sustained = hot4("101000");
    sustained[3].0 = "100001";
    let split = |mid: &'static str| {
        vec![
            ("101000", "1"),
            ("101000", "3"),
            ("101000", "5"),
            (mid, "6"),
            ("101000", "7"),
            ("101000", "9"),
            ("101000", "11"),
        ]
    };
    let at = |last: &'static str| {
        vec![
            ("101000", "1"),
            ("101000", "4"),
            ("101000", "7"),
            ("101000", last),
        ]
    };
    let cases: Vec<Case> = vec![
        ("sustained", "90000", sustained, Some("10.5")),
        ("exactly 10 s", "90000", at("11"), Some("10.0")),
        ("9.999 s", "90000", at("10.999"), None),
        ("at 100.000", "90000", hot4("100000"), None),
        (
            "conservative length",
            "90000",
            vec![
                ("101000", "1 1.5"),
                ("101000", "4 4.5"),
                ("101000", "7 7.5"),
                ("101000", "11 11.4"),
            ],
            None,
        ),
        ("reset on cool", "90000", split("90000"), None),
        ("reset on unreadable", "90000", split("x"), None),
        (
            "gap",
            "90000",
            vec![("101000", "1"), ("101000", "12")],
            None,
        ),
        (
            "gap is t1 - t0",
            "90000",
            vec![
                ("101000", "1"),
                ("101000", "4"),
                ("101000", "7 7"),
                ("101000", "12.5 13.5"),
            ],
            None,
        ),
        (
            "no admission credit",
            "101000",
            vec![
                ("101000", "0.5"),
                ("101000", "3.5"),
                ("101000", "6.5"),
                ("101000", "9.5"),
                ("101000", "10.2"),
            ],
            None,
        ),
    ];
    let runs: Vec<_> = cases
        .into_iter()
        .map(|(name, admit, readings, void)| {
            std::thread::spawn(move || {
                let mut points = vec!["ready:warm-up 1".to_string()];
                points.extend((1..=readings.len()).map(|k| format!("sample:warm-up 1:{k}")));
                points.push("end:warm-up 1".into());
                let p: Vec<&str> = points.iter().map(|s| s.as_str()).collect();
                let r = watch_run(
                    &[(0, "acpitz", "70000"), (1, "x86_pkg_temp", admit)],
                    &p,
                    &[("CDO_SPEED_HEAT_SAMPLE_S", "3")],
                    &[],
                    |bar, z| {
                        barrier_go(bar, &points[0], "0");
                        for (k, (temp, clock)) in readings.iter().enumerate() {
                            set_temp(z, 1, temp);
                            barrier_go(bar, &points[k + 1], clock);
                        }
                        set_temp(z, 1, "90000");
                        barrier_go(bar, points.last().unwrap(), "20");
                    },
                );
                (name, void, r)
            })
        })
        .collect();
    for h in runs {
        let (name, void, (code, text, json)) = h.join().unwrap();
        let during = &json["cool_waits"][0]["during"];
        assert_eq!(
            code,
            Some(if void.is_some() { 66 } else { 0 }),
            "{name}: {text}"
        );
        assert_eq!(
            text.contains("cdo-speed: VOID: heat"),
            void.is_some(),
            "{name}: {text}"
        );
        if let Some(s) = void {
            assert!(
                line_with(&text, "cdo-speed: VOID: heat").contains(&format!(
                    "package thermal_zone1 above 100 C for {s} s during warm-up 1"
                )),
                "{name}: {text}"
            );
        }
        assert!(during.is_object(), "{name}: {json}");
    }
}

/// ⟨TLS-312⟩ Only readings wholly inside the block's [S, E] count, and the
/// block's one admission read is fresh:
/// - a reading straddling E (4.9 to 5.1, E 5) at 100 C: left out, no VOID;
/// - a sweep released only once E is set (the `end:` barrier's `.eset`, r1 sol),
///   its reading at 6, published before the join (the `join:` barrier, r2 sol):
///   left out, no VOID;
/// - a reading before S (S 5, the reading at 1, r1 Fable I4): left out, no VOID;
/// - acpitz at 100 C at the admission read (zone cooled at `ready`): VOID "as
///   warm-up 1 started", and (r1, Fable M4) the run stops before its timed work;
///   with the watch off too (r2, sol: VOID 66, not 2);
/// - 95 C then 70 C: the block's max stays 95.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_counts_only_readings_inside_the_block() {
    let pts = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let straddle = std::thread::spawn(move || {
        let p = pts(&["ready:warm-up 1", "sample:warm-up 1:1", "end:warm-up 1"]);
        let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
        watch_run(&[(0, "acpitz", "70000")], &r, &[], &[], |bar, z| {
            barrier_go(bar, &p[0], "0");
            set_temp(z, 0, "100000");
            barrier_go(bar, &p[1], "4.9 5.1");
            set_temp(z, 0, "70000");
            barrier_go(bar, &p[2], "5");
        })
    });
    let after = std::thread::spawn(move || {
        let p = pts(&[
            "ready:warm-up 1",
            "sample:warm-up 1:1",
            "end:warm-up 1",
            "join:warm-up 1",
        ]);
        let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
        watch_run(&[(0, "acpitz", "70000")], &r, &[], &[], |bar, z| {
            barrier_go(bar, &p[0], "0");
            wait_file(&bar.join(format!("{}.reached", p[2])));
            wait_file(&bar.join(format!("{}.reached", p[1])));
            write_whole(&bar.join(format!("{}.go", p[2])), "5");
            wait_file(&bar.join(format!("{}.eset", p[2])));
            set_temp(z, 0, "100000");
            barrier_go(bar, &p[1], "6");
            set_temp(z, 0, "70000");
            // r2 (sol): the join waits here until the reading is published, so
            // the 5 s join bound plays no part.
            barrier_go(bar, &p[3], "");
        })
    });
    let before = std::thread::spawn(move || {
        let p = pts(&["ready:warm-up 1", "sample:warm-up 1:1", "end:warm-up 1"]);
        let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
        watch_run(&[(0, "acpitz", "70000")], &r, &[], &[], |bar, z| {
            barrier_go(bar, &p[0], "5");
            set_temp(z, 0, "100000");
            barrier_go(bar, &p[1], "1");
            set_temp(z, 0, "70000");
            barrier_go(bar, &p[2], "10");
        })
    });
    let admit = std::thread::spawn(move || {
        let p = pts(&["ready:warm-up 1"]);
        let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
        watch_run(&[(0, "acpitz", "100000")], &r, &[], &[], |bar, z| {
            wait_file(&bar.join(format!("{}.reached", p[0])));
            set_temp(z, 0, "70000");
            barrier_go(bar, &p[0], "0");
        })
    });
    // r2 (sol): with the watch off (no DURING record), the hot admission's early
    // stop is still VOID 66, never 2.
    let admit_off = std::thread::spawn(move || {
        watch_run(
            &[(0, "acpitz", "100000")],
            &[],
            &[("CDO_SPEED_HEAT_WATCH", "off")],
            &[],
            |_, _| {},
        )
    });
    let max = std::thread::spawn(move || {
        let p = pts(&[
            "ready:warm-up 1",
            "sample:warm-up 1:1",
            "sample:warm-up 1:2",
            "end:warm-up 1",
        ]);
        let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
        watch_run(&[(0, "acpitz", "70000")], &r, &[], &[], |bar, z| {
            barrier_go(bar, &p[0], "0");
            set_temp(z, 0, "95000");
            barrier_go(bar, &p[1], "1");
            set_temp(z, 0, "70000");
            barrier_go(bar, &p[2], "2");
            barrier_go(bar, &p[3], "5");
        })
    });

    for (name, h) in [
        ("straddle", straddle),
        ("after E", after),
        ("before S", before),
    ] {
        let (code, text, json) = h.join().unwrap();
        assert_eq!(code, Some(0), "{name}: {text}");
        assert!(!text.contains("cdo-speed: VOID"), "{name}: {text}");
        let during = &json["cool_waits"][0]["during"];
        assert_eq!(during["filtered"], 1, "{name}: {json}");
        assert_eq!(during["counted"]["acpitz"], 0, "{name}: {json}");
    }
    let (code, text, json) = admit.join().unwrap();
    assert_eq!(code, Some(66), "{text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat").contains("acpitz 100.0 C as warm-up 1 started"),
        "{text}"
    );
    assert_eq!(json["cool_waits"][0]["admit_fresh_c"], 100.0, "{json}");
    assert_eq!(json["verdict"], "VOID", "{json}");
    assert!(
        text.contains("acpitz 100.0 C as warm-up 1 started: the run cannot count")
            && !text.contains("round 0, warm-up 1 of 2"),
        "stopped before the timed work: {text}"
    );
    let (code, text, json) = admit_off.join().unwrap();
    assert_eq!(code, Some(66), "watch off: {text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat").contains("acpitz 100.0 C as warm-up 1 started"),
        "watch off: {text}"
    );
    assert_eq!(json["verdict"], "VOID", "watch off: {json}");
    let (code, text, json) = max.join().unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        json["cool_waits"][0]["during"]["acpitz_max_c"], 95.0,
        "{json}"
    );
    assert_eq!(
        json["cool_waits"][0]["during"]["counted"]["acpitz"], 2,
        "{json}"
    );
}

/// ⟨TLS-312⟩ A kept reading never voids: zone 0 (acpitz, 100 C) is removed after
/// the heat wait's first read (TLS-311 keeps its 100 C: HOT), beside zone 1 at
/// 70 C; the host's pressure calms only then, so the admission read finds zone 0
/// gone. Its fresh value is 70 C: HOT, never VOID.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_never_voids_on_a_kept_reading() {
    let dir = tempfile::tempdir().unwrap();
    let zones = dir.path().join("thermal");
    thermal_zone(&zones, 0, "acpitz", "100000");
    thermal_zone(&zones, 1, "acpitz", "70000");
    let host = dir.path().join("host");
    write_whole(&host, "some avg10=80.00 avg60=70.00 avg300=60.00 total=0\n");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let remover = {
        let (zone, host) = (zones.join("thermal_zone0"), host.clone());
        on_temp_reads(&zone.clone(), stop.clone(), move |_| {
            std::fs::remove_dir_all(&zone).unwrap();
            write_whole(&host, "some avg10=1.00 avg60=1.00 avg300=1.00 total=0\n");
            false
        })
    };
    let (code, text) = speed_with_stub(
        dir.path(),
        "1.0",
        &[],
        &[
            ("CDO_SPEED_THERMAL_DIR", zones.to_str().unwrap()),
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.to_str().unwrap()),
            ("CDO_SPEED_COOL_WAIT_S", "0"),
            ("CDO_SPEED_CALM_WAIT_S", "600"),
            ("CDO_SPEED_CALM_POLL_S", "0.2"),
            ("CDO_SPEED_HEAT_SAMPLE_S", "3600"),
        ],
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    remover.join().unwrap();
    let json = speed_json(dir.path());
    let first = &json["cool_waits"][0];
    assert_eq!(
        first["admit_c"], 100.0,
        "precondition: the kept reading: {json}"
    );
    assert_eq!(first["admit_fresh_c"], 70.0, "{json}");
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("cdo-speed: VOID"), "{text}");
    assert!(
        speed_verdict(&text).contains("HOT: acpitz at or above 80.0 C before warm-up 1 (100.0 C)"),
        "{text}"
    );
}

/// ⟨TLS-312⟩ The heat rule voids a run that stops early too: the block's watch
/// is finished in its own `finally`, before the verdict paths decide. 100 C in
/// warm-up 1, then:
/// - head's build fails (a failed call): exit 66, not FAIL 1;
/// - head's server refuses `initialize` ("cannot run", no suspend): exit 66,
///   not 2;
/// - and (TLS-311's gap) a BrokenPipeError after a hot wait (head's server dies
///   after its 2nd call; the watch off): exit 2, `CANNOT RUN HOT`, no traceback.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_heat_voids_a_failed_or_stopped_run() {
    let hot_block = |knob: &'static str| {
        std::thread::spawn(move || {
            let p = ["ready:warm-up 1", "sample:warm-up 1:1", "end:warm-up 1"];
            watch_run(
                &[(0, "acpitz", "70000")],
                &p,
                &[(knob, "1")],
                &[],
                |bar, z| {
                    barrier_go(bar, p[0], "0");
                    set_temp(z, 0, "100000");
                    barrier_go(bar, p[1], "1");
                    barrier_go(bar, p[2], "5");
                },
            )
        })
    };
    let failed = hot_block("STUB_FAIL_CALL_HEAD");
    let stopped = hot_block("STUB_INIT_FAIL_HEAD");
    let pipe = std::thread::spawn(|| {
        watch_run(
            &[(0, "acpitz", "95000")],
            &[],
            &[
                ("STUB_DEAD_AFTER_CALL_HEAD", "2"),
                ("CDO_SPEED_HEAT_WATCH", "off"),
            ],
            &[],
            |_, _| {},
        )
    });

    let (code, text, json) = failed.join().unwrap();
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.contains("cdo-speed: call failed: r0.1 build"),
        "{text}"
    );
    assert!(!text.contains("cdo-speed: FAIL"), "{text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat").contains("during warm-up 1"),
        "{text}"
    );
    assert_eq!(json["verdict"], "VOID", "{json}");

    let (code, text, json) = stopped.join().unwrap();
    assert_eq!(code, Some(66), "{text}");
    assert!(text.contains("initialize failed"), "{text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat").contains("during warm-up 1"),
        "{text}"
    );
    assert_eq!(json["verdict"], "VOID", "{json}");

    let (code, text, json) = pipe.join().unwrap();
    assert_eq!(code, Some(2), "{text}");
    assert!(!text.contains("Traceback"), "{text}");
    assert!(text.contains("BrokenPipeError"), "{text}");
    assert!(
        line_with(&text, "cdo-speed: CANNOT RUN")
            .contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)"),
        "{text}"
    );
    assert_eq!(json["verdict"], "CANNOT RUN", "{json}");
}

/// ⟨TLS-312⟩ A watch read that hangs after valid heat evidence: warm-up 1's
/// first sweep reads 100 C, its second hangs (CDO_SPEED_THERMAL_READ_HANG, from
/// the 2nd attempt). The block's stop is bounded (the join's 5 s), the evidence
/// survives (exit 66, VOID), the gap is said, and no second watch thread starts
/// while the stuck one lives: warm-up 2 and the round are "not watched", and
/// the hung path saw exactly 2 attempts (a second thread, polling every 0.05 s,
/// would add more).
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_survives_a_hung_read() {
    let p = [
        "ready:warm-up 1",
        "sample:warm-up 1:1",
        "sample:warm-up 1:2",
        "end:warm-up 1",
    ];
    let dir = tempfile::tempdir().unwrap();
    let attempts = dir.path().join("thermal/hang-attempts");
    let (code, text, json) = watch_run_in(
        dir.path(),
        &[(0, "acpitz", "70000")],
        &p,
        &[
            ("CDO_SPEED_THERMAL_READ_HANG", "thermal_zone0/temp@2"),
            ("CDO_SPEED_HEAT_SAMPLE_S", "0.05"),
        ],
        &[],
        |bar, z| {
            barrier_go(bar, p[0], "0");
            set_temp(z, 0, "100000");
            barrier_go(bar, p[1], "1");
            // Cool again: warm-up 2's admission must not stop the run (r1, M4).
            set_temp(z, 0, "70000");
            wait_file(&bar.join(format!("{}.reached", p[2])));
            write_whole(&bar.join(format!("{}.go", p[2])), "2");
            barrier_go(bar, p[3], "5");
        },
    );
    assert_eq!(code, Some(66), "{text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat")
            .contains("acpitz reached 100.0 C during warm-up 1"),
        "{text}"
    );
    assert!(
        text.contains("warm-up 1: a watch read did not return within 5 s"),
        "{text}"
    );
    assert!(
        text.contains("warm-up 2: a watch read from an earlier block is still stuck"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(&attempts).unwrap().lines().count(),
        2,
        "attempts on the hung path"
    );
    // r1 (Fable I4): the stop is bounded: the join waited about 5 s, not until
    // the hung read (an hour) returned.
    let stop_s = json["cool_waits"][0]["during"]["stop_s"].as_f64().unwrap();
    assert!((4.5..30.0).contains(&stop_s), "stop_s {stop_s}: {json}");
}

/// ⟨TLS-312 r1, sol's blocker⟩ Each reading is published as it completes: in ONE
/// sweep, acpitz (zone 0) reads 100 C and the package read after it (zone 1)
/// hangs. The completed acpitz reading still voids the run (exit 66, during
/// warm-up 1). Zone 0 cools once the hang has begun (its attempt is logged), so
/// no later block sees 100 C.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_keeps_a_reading_from_a_sweep_that_hangs() {
    let p = ["ready:warm-up 1", "sample:warm-up 1:1", "end:warm-up 1"];
    let dir = tempfile::tempdir().unwrap();
    let attempts = dir.path().join("thermal/hang-attempts");
    let (code, text, _) = watch_run_in(
        dir.path(),
        &[(0, "acpitz", "70000"), (1, "x86_pkg_temp", "70000")],
        &p,
        &[("CDO_SPEED_THERMAL_READ_HANG", "thermal_zone1/temp@1")],
        &[],
        |bar, z| {
            barrier_go(bar, p[0], "0");
            set_temp(z, 0, "100000");
            wait_file(&bar.join(format!("{}.reached", p[1])));
            write_whole(&bar.join(format!("{}.go", p[1])), "1");
            wait_file(&attempts);
            set_temp(z, 0, "70000");
            barrier_go(bar, p[2], "5");
        },
    );
    assert_eq!(code, Some(66), "{text}");
    assert!(
        line_with(&text, "cdo-speed: VOID: heat")
            .contains("acpitz reached 100.0 C during warm-up 1"),
        "{text}"
    );
    assert!(
        text.contains("warm-up 1: a watch read did not return within 5 s"),
        "{text}"
    );
}

/// ⟨TLS-312 r1, Fable I2⟩ Partial coverage is said (label and `during.partial`):
/// - warm-up 1's two counted readings 4 s apart (at 1 and 5) at a nominal 1 s
///   poll: "warm-up 1: partly watched: acpitz thermal_zone0 gap 4.0 s";
/// - (r2, sol) the block's end counts, per zone: at a 4 s poll, acpitz read at 1,
///   5 and 9 (E 12: no gap over 8 s), the package read at 1 and unreadable at 5
///   and 9: "warm-up 1: partly watched: package thermal_zone1 gap 11.0 s" (1 to E),
///   though package zone 2 is read all through, and nothing said of acpitz;
/// - a watch thread that dies (its first read raises, a test hook, at a released
///   barrier, r2): "warm-up 1: partly watched: the watch thread died (RuntimeError: ...)".
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_says_a_partly_watched_block() {
    let ends = std::thread::spawn(|| {
        let p = [
            "ready:warm-up 1",
            "sample:warm-up 1:1",
            "sample:warm-up 1:2",
            "sample:warm-up 1:3",
            "end:warm-up 1",
        ];
        watch_run(
            &[
                (0, "acpitz", "70000"),
                (1, "x86_pkg_temp", "70000"),
                (2, "x86_pkg_temp", "70000"),
            ],
            &p,
            &[("CDO_SPEED_HEAT_SAMPLE_S", "4")],
            &[],
            |bar, z| {
                barrier_go(bar, p[0], "0");
                barrier_go(bar, p[1], "1");
                set_temp(z, 1, "x");
                barrier_go(bar, p[2], "5");
                barrier_go(bar, p[3], "9");
                barrier_go(bar, p[4], "12");
            },
        )
    });
    let gap = std::thread::spawn(|| {
        let p = [
            "ready:warm-up 1",
            "sample:warm-up 1:1",
            "sample:warm-up 1:2",
            "end:warm-up 1",
        ];
        watch_run(
            &[(0, "acpitz", "70000")],
            &p,
            &[("CDO_SPEED_HEAT_SAMPLE_S", "1")],
            &[],
            |bar, _| {
                barrier_go(bar, p[0], "0");
                barrier_go(bar, p[1], "1");
                barrier_go(bar, p[2], "5");
                barrier_go(bar, p[3], "6");
            },
        )
    });
    let died = std::thread::spawn(|| {
        // The read raises in the released sweep; its `.done` (written on the
        // thread's death, r2) is the rendezvous, never a poll interval.
        let p = ["ready:warm-up 1", "sample:warm-up 1:1", "end:warm-up 1"];
        watch_run(
            &[(0, "acpitz", "70000")],
            &p,
            &[("CDO_SPEED_THERMAL_READ_HANG", "thermal_zone0/temp@1!")],
            &[],
            |bar, _| {
                barrier_go(bar, p[0], "0");
                barrier_go(bar, p[1], "1");
                barrier_go(bar, p[2], "2");
            },
        )
    });
    let (code, text, json) = gap.join().unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert!(
        speed_verdict(&text).contains("warm-up 1: partly watched: acpitz thermal_zone0 gap 4.0 s"),
        "{text}"
    );
    assert_eq!(
        json["cool_waits"][0]["during"]["partial"],
        serde_json::json!(["acpitz thermal_zone0 gap 4.0 s"]),
        "{json}"
    );
    let (code, text, json) = ends.join().unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert!(
        speed_verdict(&text)
            .contains("warm-up 1: partly watched: package thermal_zone1 gap 11.0 s"),
        "{text}"
    );
    assert_eq!(
        json["cool_waits"][0]["during"]["partial"],
        serde_json::json!(["package thermal_zone1 gap 11.0 s"]),
        "{json}"
    );
    let (code, text, _) = died.join().unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert!(
        speed_verdict(&text).contains(
            "warm-up 1: partly watched: the watch thread died (RuntimeError: test hook: the watch thread dies)"
        ),
        "{text}"
    );
}

/// ⟨TLS-312 r1, Fable I5⟩ A test barrier that is never released fails the run
/// (exit 2, a FAILED line); it never goes on with the real clock.
#[cfg(target_os = "linux")]
#[test]
fn speed_barrier_time_out_fails_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let spec = format!("{}@1:ready:warm-up 1", dir.path().display());
    let (code, text, _) = watch_run(
        &[(0, "acpitz", "70000")],
        &[],
        &[("CDO_SPEED_TEST_BARRIERS", spec.as_str())],
        &[],
        |_, _| {},
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("cdo-speed: FAILED: test barrier ready:warm-up 1 not released within 1 s"),
        "{text}"
    );
    assert!(!text.contains("cdo-speed: PASS"), "{text}");
}

/// ⟨TLS-312 r1, Fable I3/M6, sol⟩ With the watch ON, a suspend and the heat rule
/// share ONE anchored VOID line (the tail once), speed.json's `void` has both
/// sources, and the HOT label joins the wait's reading and the watch's: acpitz
/// at 95 C before every block, 100 C read inside warm-up 1, a 5 s suspend.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_joins_a_suspend_and_heat() {
    let reading = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(reading.path(), "100").unwrap();
    let path = reading.path().display().to_string();
    let p = ["ready:warm-up 1", "sample:warm-up 1:1", "end:warm-up 1"];
    let (code, text, json) = watch_run(
        &[(0, "acpitz", "95000")],
        &p,
        &[
            ("CDO_HOST_SUSPENDED_FILE", path.as_str()),
            ("STUB_SUSPEND_CALL", "2"),
            ("STUB_SUSPEND_S", "5"),
        ],
        &[],
        |bar, z| {
            barrier_go(bar, p[0], "0");
            set_temp(z, 0, "100000");
            barrier_go(bar, p[1], "1");
            set_temp(z, 0, "95000");
            barrier_go(bar, p[2], "5");
        },
    );
    assert_eq!(code, Some(66), "{text}");
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("cdo-speed: VOID: "))
        .collect();
    assert_eq!(lines.len(), 1, "{text}");
    let line = lines[0];
    assert!(
        line.starts_with("cdo-speed: VOID: host suspended ")
            && line.contains(
                "; heat (nominal 3600 s polling): acpitz reached 100.0 C during warm-up 1"
            )
            && line.matches(": nothing is judged; re-run").count() == 1
            && line.contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)")
            && line.contains("; acpitz reached 100 C during warm-up 1"),
        "{line}"
    );
    let sources: Vec<&str> = json["void"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"].as_str().unwrap())
        .collect();
    assert!(
        sources.contains(&"clock") && sources.contains(&"heat"),
        "{json}"
    );
    assert_eq!(
        json["hot"][0],
        serde_json::json!({"block": "warm-up 1", "acpitz_c": 95.0, "during_c": 100.0}),
        "{json}"
    );
}

/// ⟨TLS-312⟩ Coverage is said per kind, and a bound that is not the default is
/// on the verdict: one acpitz zone at 70 C (read every 0.2 s) and no package
/// zone, the bound 90 C: `package: no x86_pkg_temp zone readable` (the readable
/// acpitz hides nothing) and `(heat bound CDO_SPEED_COOL_C=90 C, default 80 C)`.
#[cfg(target_os = "linux")]
#[test]
fn speed_watch_says_what_it_did_not_watch() {
    let (code, text, _) = watch_run(
        &[(0, "acpitz", "70000")],
        &[],
        &[
            ("CDO_SPEED_COOL_C", "90"),
            ("CDO_SPEED_HEAT_SAMPLE_S", "0.2"),
        ],
        &[],
        |_, _| {},
    );
    assert_eq!(code, Some(0), "{text}");
    let verdict = speed_verdict(&text);
    assert!(
        verdict.contains("package: no x86_pkg_temp zone readable"),
        "{verdict}"
    );
    assert!(!verdict.contains("acpitz: no acpitz zone"), "{verdict}");
    assert!(
        verdict.contains("(heat bound CDO_SPEED_COOL_C=90 C, default 80 C)"),
        "{verdict}"
    );
}

/// ⟨TLS-311 gap, TLS-312⟩ The heat wait before each round is outside the rounds'
/// stall share: while round 1 waits (its barrier, inside the excluded wait),
/// the container's `some total` rises by 1000 s; the rounds' share stays 0 and
/// the verdict has no UNDER LOAD.
#[cfg(target_os = "linux")]
#[test]
fn speed_round_heat_wait_is_outside_the_stall_share() {
    let (code, text, json) = watch_run(
        &[(0, "acpitz", "70000")],
        &["round-wait:1"],
        &[],
        &[],
        |bar, _| {
            wait_file(&bar.join("round-wait:1.reached"));
            let pressure = bar.parent().unwrap().join("pressure");
            write_whole(
                &pressure,
                "some avg10=1.00 avg60=1.00 avg300=1.00 total=1000000000\n\
                 full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
            );
            write_whole(&bar.join("round-wait:1.go"), "");
        },
    );
    assert_eq!(code, Some(0), "{text}");
    let share = json["stall_shares"]["rounds"].as_f64().unwrap();
    assert!(share < 15.0, "rounds share {share}: {json}");
    assert!(!text.contains("UNDER LOAD"), "{text}");
}

/// ⟨TLS-311 gap⟩ HOT is on every VOID line (the watch off: the waits' HOT): a
/// zone at 95 C and a host suspend
/// - during a call (the verdict's VOID);
/// - before a call that fails (the failed call's VOID);
/// - inside the calls of a run that cannot run (head refuses `initialize`).
#[cfg(target_os = "linux")]
#[test]
fn speed_says_hot_on_every_void_line() {
    let cases: [&[(&str, &str)]; 3] = [
        &[("STUB_SUSPEND_CALL", "2"), ("STUB_SUSPEND_S", "5")],
        &[
            ("STUB_FAIL_CALL_HEAD", "1"),
            ("STUB_CLOCK_AT_START", "base:30"),
        ],
        &[
            ("STUB_INIT_FAIL_HEAD", "1"),
            ("STUB_CLOCK_AT_START", "head:30"),
        ],
    ];
    let runs: Vec<_> = cases
        .iter()
        .map(|env| {
            let env: Vec<(String, String)> = env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            std::thread::spawn(move || {
                let reading = tempfile::NamedTempFile::new().unwrap();
                std::fs::write(reading.path(), "100").unwrap();
                let path = reading.path().display().to_string();
                let mut all: Vec<(&str, &str)> =
                    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                all.extend([
                    ("CDO_HOST_SUSPENDED_FILE", path.as_str()),
                    ("CDO_SPEED_HEAT_WATCH", "off"),
                ]);
                watch_run(&[(0, "acpitz", "95000")], &[], &all, &[], |_, _| {})
            })
        })
        .collect();
    for (i, h) in runs.into_iter().enumerate() {
        let (code, text, json) = h.join().unwrap();
        assert_eq!(code, Some(66), "case {i}: {text}");
        assert!(
            line_with(&text, "cdo-speed: VOID: host suspended")
                .contains("HOT: acpitz at or above 80.0 C before warm-up 1 (95.0 C)"),
            "case {i}: {text}"
        );
        assert_eq!(json["verdict"], "VOID", "case {i}: {json}");
    }
}

/// ⟨TLS-312⟩ cdo-gate's summary quotes a VOID phase's own reason (here the heat
/// rule's), never an assumed "host suspend".
#[cfg(target_os = "linux")]
#[test]
fn gate_summary_quotes_the_void_reason() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let line = "VOID: heat (nominal 1 s polling): acpitz reached 100.0 C during round 1: \
                nothing is judged; re-run";
    std::fs::write(logs.join("speed.status"), "66 600\n").unwrap();
    std::fs::write(logs.join("speed.log"), format!("  12 cdo-speed: {line}\n")).unwrap();
    std::fs::write(logs.join("speed.void"), format!("{line}\n")).unwrap();
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg(format!("--summary={}", logs.display()))
        .output()
        .unwrap();
    let summary = String::from_utf8_lossy(&out.stdout);
    assert!(
        summary.contains(&format!("cdo-gate:   VOID phase speed (re-run): {line}")),
        "{summary}"
    );
    assert!(!summary.contains("host suspend"), "{summary}");
}

/// ⟨TLS-312⟩ The A/A mode judges nothing: one binary on both sides, fixed calls,
/// the watch on: `cdo-speed: A/A (not a gate verdict): watch on, would be PASS`,
/// exit 0, speed.json `verdict: "A/A"` with what the eligibility check reads
/// (`aa`: the watch, the cores, the binary, the end reads).
#[cfg(target_os = "linux")]
#[test]
fn speed_aa_mode_judges_nothing() {
    let extra = [
        "--aa-heat-watch",
        "on",
        "--rounds",
        "3",
        "--max-rounds",
        "3",
    ];
    let (code, text, json) = watch_run(&[(0, "acpitz", "70000")], &[], &[], &extra, |_, _| {});
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with("cdo-speed: A/A (not a gate verdict): watch on, would be PASS")),
        "{text}"
    );
    assert!(!text.contains("cdo-speed: PASS"), "{text}");
    assert_eq!(json["verdict"], "A/A", "{json}");
    assert_eq!(json["aa"]["watch"], "on", "{json}");
    assert_eq!(json["aa"]["end_acpitz_c"], 70.0, "{json}");
    assert!(json["aa"]["affinity"].is_array(), "{json}");
    // r1 (sol): each block's E - S, the CPU-cost denominator, on both arms.
    assert!(
        json["aa"]["block_s"]["round 3"]
            .as_f64()
            .is_some_and(|s| s > 0.0),
        "{json}"
    );
}

/// ⟨TLS-312 r1⟩ The A/A never judges: an attempt whose warm-up passes contradict
/// (an extra pair would run, so the calls are not fixed; sol) is rejected, exit
/// 2; a failed call says `call failed`, never `FAIL` (Fable M2), exit 2. The
/// watch-off arm records `block_s` too.
#[cfg(target_os = "linux")]
#[test]
fn speed_aa_mode_rejects_what_it_cannot_compare() {
    let aa = |arm: &'static str| ["--aa-heat-watch", arm, "--rounds", "3", "--max-rounds", "3"];
    let extra_pair = std::thread::spawn(move || {
        watch_run(
            &[(0, "acpitz", "70000")],
            &[],
            &[
                ("STUB_SECOND_FACTOR", "1.0"),
                ("STUB_TESTS_HEAD_BY_PASS", "1.0,2.4,1.0,2.4"),
                ("STUB_BUILD_S", "0.8"),
                ("STUB_EXTRA_S", "0.05:0"),
            ],
            &aa("on"),
            |_, _| {},
        )
    });
    let failed = std::thread::spawn(move || {
        watch_run(
            &[(0, "acpitz", "70000")],
            &[],
            &[("STUB_FAIL_CALL_HEAD", "1")],
            &aa("on"),
            |_, _| {},
        )
    });
    let off = std::thread::spawn(move || {
        watch_run(&[(0, "acpitz", "70000")], &[], &[], &aa("off"), |_, _| {})
    });

    let (code, text, _) = extra_pair.join().unwrap();
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("cdo-speed: A/A (not a gate verdict): attempt rejected"),
        "{text}"
    );
    assert!(!text.contains("one more flipped pair"), "{text}");

    let (code, text, _) = failed.join().unwrap();
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("cdo-speed: A/A (not a gate verdict): call failed"),
        "{text}"
    );
    assert!(!text.contains("cdo-speed: FAIL"), "{text}");

    let (code, text, json) = off.join().unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("cdo-speed: A/A (not a gate verdict): watch off"),
        "{text}"
    );
    assert!(
        json["aa"]["block_s"]["warm-up 1"]
            .as_f64()
            .is_some_and(|s| s > 0.0),
        "{json}"
    );
}

/// ⟨TLS-108⟩ `ci-steps perf-bounds` with a stand-in test binary (`body`, a bash
/// script it runs instead of building `perf_bounds`) on a private slot, plus
/// `extra` environment. Returns (exit code, stdout+stderr).
#[cfg(target_os = "linux")]
fn perf_bounds_step(
    dir: &std::path::Path,
    body: &str,
    extra: &[(&str, &std::ffi::OsStr)],
) -> (Option<i32>, String) {
    let out = perf_bounds_cmd(dir, body, extra)
        .output()
        .expect("spawn ci-steps perf-bounds");
    (
        out.status.code(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// The command [`perf_bounds_step`] runs.
#[cfg(target_os = "linux")]
fn perf_bounds_cmd(
    dir: &std::path::Path,
    body: &str,
    extra: &[(&str, &std::ffi::OsStr)],
) -> std::process::Command {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("perf-bounds-stand-in");
    // ⟨TLS-113⟩ The step first asks the binary for its tests (`--list`): the
    // stand-in lists as many `release_checks::` tests as tests/perf_bounds.rs
    // declares (STUB_LISTED overrides it) and STUB_IGNORED ignored ones.
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/perf_bounds.rs"))
        .unwrap();
    let declared = src
        .split_once("\nmod release_checks")
        .expect("tests/perf_bounds.rs has `mod release_checks`")
        .1
        .lines()
        .filter(|l| l.trim() == "#[test]")
        .count();
    std::fs::write(
        &bin,
        format!(
            "#!/usr/bin/env bash\n\
             if [ \"$1\" = --list ]; then\n\
             case \" $* \" in *\" --ignored \"*) n=${{STUB_IGNORED:-0}} ;; *) n=${{STUB_LISTED:-{declared}}} ;; esac\n\
             for ((i = 0; i < n; i++)); do echo \"release_checks::t$i: test\"; done; exit 0\n\
             fi\n{body}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = crate::clean_env::command("bash");
    private_slot(&mut cmd, dir)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/ci-steps"))
        .arg("perf-bounds")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("CI_STEPS_PERF_BOUNDS_BIN", &bin)
        // TLS-149: no host pressure (no wait for the real host) unless `extra` gives one.
        .env("CDO_SPEED_HOST_PRESSURE_FILE", "/dev/null")
        // TLS-190: never the host's real suspend log unless `extra` gives one
        // (none here: the clock decides).
        .env("CDO_SLEEP_LOG", dir.join("sleep.jsonl"));
    for (k, v) in extra {
        cmd.env(k, v);
    }
    cmd
}

/// ⟨TLS-149⟩ A `ci-steps perf-bounds` ([`perf_bounds_cmd`]) running in its own
/// process group (killed with it when dropped): its stdout and stderr lines
/// come on one channel, and every wait on it has a watchdog, so a wait that
/// never ends fails the test instead of hanging it.
#[cfg(target_os = "linux")]
struct PerfBoundsRun {
    child: crate::cdo_slot::Reap,
    lines: std::sync::mpsc::Receiver<String>,
    text: String,
}

#[cfg(target_os = "linux")]
impl PerfBoundsRun {
    fn spawn(dir: &std::path::Path, body: &str, extra: &[(&str, &std::ffi::OsStr)]) -> Self {
        use std::io::BufRead;
        let mut cmd = perf_bounds_cmd(dir, body, extra);
        // Its own group already (private_slot): Reap kills the group.
        let mut child = cmd
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn ci-steps perf-bounds");
        let (tx, lines) = std::sync::mpsc::channel();
        let out: Box<dyn std::io::Read + Send> = Box::new(child.stdout.take().unwrap());
        let err: Box<dyn std::io::Read + Send> = Box::new(child.stderr.take().unwrap());
        for stream in [out, err] {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(stream)
                    .lines()
                    .map_while(Result::ok)
                {
                    let _ = tx.send(line);
                }
            });
        }
        Self {
            child: crate::cdo_slot::Reap(child),
            lines,
            text: String::new(),
        }
    }

    /// Waits (at most `secs`) for a line holding `what`; the text so far.
    fn wait_for(&mut self, what: &str, secs: u64) -> &str {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        while !self.text.contains(what) {
            let left = end.saturating_duration_since(std::time::Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) => {
                    self.text.push_str(&l);
                    self.text.push('\n');
                }
                Err(_) => panic!("watchdog: no {what:?} within {secs} s: {}", self.text),
            }
        }
        &self.text
    }

    /// Waits (at most `secs`) for the step to end: (exit code, all its text).
    fn finish(mut self, secs: u64) -> (Option<i32>, String) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        let status = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s;
            }
            assert!(
                std::time::Instant::now() < end,
                "watchdog: the step ran past {secs} s: {}",
                self.text
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        // The readers end with the pipes; give them a moment to drain.
        while let Ok(l) = self
            .lines
            .recv_timeout(std::time::Duration::from_millis(500))
        {
            self.text.push_str(&l);
            self.text.push('\n');
        }
        (status.code(), std::mem::take(&mut self.text))
    }
}

/// The stand-in body that prints the slot's status from inside the timed run.
#[cfg(target_os = "linux")]
fn status_from_inside() -> String {
    // `status` exits 1 while the slot is held; the stand-in's exit is the step's.
    format!(
        "bash '{}/scripts/cdo-slot' status || true",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// ⟨TLS-108⟩ The perf-bounds step times its test binary under a TIMED slot hold:
/// with no hold to share it takes the slot itself, marks it timed, then runs the
/// binary (which sees the timed mark: the status it prints from inside says
/// "timed by perf-bounds since"), and prints the timing line. The binary's exit
/// is the step's.
///
/// Mutation (2026-11-20): the `cdo-slot acquire ... --timed` call dropped from
/// `run_perf_bounds` -> no "timed by perf-bounds" (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_runs_under_a_timed_slot_hold() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = perf_bounds_step(dir.path(), &status_from_inside(), &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("cdo-slot: taken by perf-bounds (perf-bounds timing)")
            && text.contains("cdo-slot: timed by perf-bounds (perf-bounds timing)"),
        "{text}"
    );
    assert!(
        text.contains("timed by perf-bounds since"),
        "the binary ran inside the timed hold: {text}"
    );
    assert!(
        text.contains("ci-steps: perf-bounds timing: ") && text.contains("exit 0;"),
        "{text}"
    );
    let (code, text) = perf_bounds_step(dir.path(), "exit 3", &[]);
    assert_eq!(code, Some(3), "the binary's exit is the step's: {text}");
}

/// ⟨TLS-113⟩ The step fails, before it takes the slot or runs anything, when
/// the binary does not hold every timing test: built with debug assertions
/// (an inherited `CARGO_PROFILE_RELEASE_FAST_DEBUG_ASSERTIONS=true` compiles
/// `release_checks` out, and the two tests left passed; review r2, sol), one
/// short, or a test ignored. A real dev-profile binary lists 0 of the 12 and a
/// real release-fast one all 12
/// (`/work/.al-sem/tools-notes/tls113/r3-perf-bounds-real-binaries.log`).
///
/// Proof (2026-11-21): the `perf_bounds_incomplete` call removed from
/// `run_perf_bounds` -> FAILED (the stand-in listing 0 ran and passed);
/// restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_refuses_a_binary_without_its_timing_tests() {
    let dir = tempfile::tempdir().unwrap();
    for (env, says) in [
        (
            ("STUB_LISTED", "0"),
            "the timing tests would not run: the binary has 0 of the ",
        ),
        (("STUB_LISTED", "11"), "the binary has 11 of the "),
        (("STUB_IGNORED", "1"), "1 of its tests are ignored"),
    ] {
        let (code, text) = perf_bounds_step(
            dir.path(),
            "echo stand-in ran",
            &[(env.0, std::ffi::OsStr::new(env.1))],
        );
        assert_eq!(code, Some(1), "{env:?}: {text}");
        assert!(text.contains(says), "{env:?}: {text}");
        assert!(!text.contains("stand-in ran"), "{env:?}: {text}");
        assert!(!text.contains("cdo-slot: taken"), "{env:?}: {text}");
    }
}

/// ⟨TLS-108⟩ A build still running when the timing is to begin: the step times
/// nothing (the stand-in binary never runs) and fails. The stand-in build is
/// bash through a symlink named `t108b<test pid>`, matched by cdo-slot's
/// `pgrep -x` (CDO_SLOT_BUILD_NAMES).
///
/// Mutation (2026-11-20): exit 6 accepted like 0 (the `6)` arm merged into
/// `0 | 4`) -> the binary runs beside the build (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_times_nothing_beside_a_build() {
    let dir = tempfile::tempdir().unwrap();
    let fake_name = format!("t108b{}", std::process::id());
    let fake = dir.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let build = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(&mut crate::clean_env::command(&fake))
            .args(["-c", "read -t 600 _ || true"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let ran = dir.path().join("ran");
    let (code, text) = perf_bounds_step(
        dir.path(),
        &format!("touch '{}'", ran.display()),
        &[
            ("CDO_SLOT_BUILD_NAMES", fake_name.as_ref()),
            ("CDO_SLOT_TIMED_WAIT_S", "1".as_ref()),
        ],
    );
    drop(build);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("timed nothing"), "{text}");
    assert!(
        text.contains(&format!("({fake_name})")),
        "the refusal names the build: {text}"
    );
    assert!(!ran.exists(), "the binary ran beside a build: {text}");
}

/// ⟨TLS-108⟩ Where no slot can be held (a GitHub-hosted runner: CI runs this
/// step), the step runs the binary with no hold and says so (review r1, Fable and
/// sol: holding it there failed or hung CI). ⟨TLS-316⟩ With GITHUB_ACTIONS alone, or on
/// a self-hosted runner, it takes its slot (a usable one is there) like any local run.
///
/// Mutation (2026-11-20): `perf_bounds_no_slot` always empty -> the hold is
/// taken on the runner ("taken by perf-bounds", red); restored, green.
/// TLS-316's proof (with Edit, reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_holds_no_slot_only_on_a_hosted_runner() {
    for (name, env) in RUNNERS {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let env: Vec<(&str, &std::ffi::OsStr)> =
            env.iter().map(|(k, v)| (*k, v.as_ref())).collect();
        let (code, text) =
            perf_bounds_step(dir.path(), &format!("touch '{}'", ran.display()), &env);
        assert_eq!(code, Some(0), "{name}: {text}");
        assert!(ran.exists(), "{name}: {text}");
        let hosted = name == "hosted";
        assert_eq!(
            text.contains("(no CDO slot held: a GitHub-hosted runner)"),
            hosted,
            "{name}: {text}"
        );
        assert_eq!(
            text.contains("taken by perf-bounds"),
            !hosted,
            "{name}: {text}"
        );
    }
}

/// ⟨TLS-108⟩ Inside a hold (land's token) the step shares it: it marks it timed
/// without taking the slot, and the binary runs inside the timed mark.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_shares_the_hold_it_runs_in() {
    let dir = tempfile::tempdir().unwrap();
    let holder = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(std::process::Command::new("sleep").arg("600"))
            .spawn()
            .unwrap(),
    );
    let mut acquire = crate::clean_env::command("bash");
    let held = private_slot(&mut acquire, dir.path())
        .args([
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot"),
            "acquire",
            "land",
            "test landing",
            "--bind",
        ])
        .arg(holder.0.id().to_string())
        .env("CDO_SLOT_TOKEN", "tok-108")
        .output()
        .unwrap();
    assert!(held.status.success(), "{held:?}");
    let (code, text) = perf_bounds_step(
        dir.path(),
        &status_from_inside(),
        &[("CDO_SLOT_TOKEN", "tok-108".as_ref())],
    );
    drop(holder);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("taken by perf-bounds"), "it shares: {text}");
    assert!(text.contains("timed by perf-bounds since"), "{text}");
}

/// ⟨TLS-108⟩ A `ci-steps` parked in `acquire --wait` (a lane's own gate queued
/// behind a landing) is not a running build: the landing's timed step inside its
/// hold does not wait for it (review r1, Fable and sol: the two waited on each
/// other until CDO_SLOT_TIMED_WAIT_S, then the landing failed). The parked script
/// is named `t108p<test pid>` and listed as a build script, so only the fix in
/// `foreign_builds` (ancestors of a queued waiter are skipped) lets the timing go.
///
/// Mutation (2026-11-20): the `parked` skip dropped from `foreign_builds` -> the
/// step is refused, exit 1, "timed nothing" (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_does_not_wait_for_a_parked_gate() {
    let dir = tempfile::tempdir().unwrap();
    let slot = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");
    let holder = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(std::process::Command::new("sleep").arg("600"))
            .spawn()
            .unwrap(),
    );
    let mut acquire = crate::clean_env::command("bash");
    let held = private_slot(&mut acquire, dir.path())
        .args([slot, "acquire", "land", "test landing", "--bind"])
        .arg(holder.0.id().to_string())
        .env("CDO_SLOT_TOKEN", "tok-108p")
        .output()
        .unwrap();
    assert!(held.status.success(), "{held:?}");
    let script_name = format!("t108p{}", std::process::id());
    let script = dir.path().join(&script_name);
    std::fs::write(
        &script,
        format!("bash '{slot}' acquire lane 'queued gate' --wait --bind $$\nsleep 600\n"),
    )
    .unwrap();
    let mut park = crate::clean_env::command("bash");
    let parked = crate::cdo_slot::Reap(
        private_slot(&mut park, dir.path())
            .arg(&script)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    // Its ticket in the queue: it is parked.
    let queue = dir.path().join("slot").join("queue");
    let start = std::time::Instant::now();
    while std::fs::read_dir(&queue).map_or(true, |mut d| d.next().is_none()) {
        // A hang guard only (TLS-150: 30 s is no property; 120 s as this
        // file's other hang guards).
        assert!(start.elapsed().as_secs() < 120, "the waiter never queued");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (code, text) = perf_bounds_step(
        dir.path(),
        "true",
        &[
            ("CDO_SLOT_TOKEN", "tok-108p".as_ref()),
            ("CDO_SLOT_BUILD_SCRIPTS", script_name.as_ref()),
            ("CDO_SLOT_TIMED_WAIT_S", "2".as_ref()),
        ],
    );
    drop(parked);
    drop(holder);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("timed by perf-bounds"), "{text}");
}

/// The stall-total line of a cpu.pressure file.
#[cfg(target_os = "linux")]
fn pressure_line(total: u64) -> String {
    format!(
        "some avg10=0.00 avg60=0.00 avg300=0.00 total={total}\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
    )
}

/// ⟨TLS-149⟩ A host /proc/pressure/cpu with `some avg60=<avg60> total=<total>`.
#[cfg(target_os = "linux")]
fn host_pressure_line(avg60: &str, total: u64) -> String {
    format!(
        "some avg10=0.00 avg60={avg60} avg300=0.00 total={total}\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
    )
}

/// ⟨TLS-149⟩ How long (awake seconds) a stand-in run must last for a test that
/// expects a share, so a slow host cannot turn it into "not available" (a
/// load-only flake, as TLS-150 was). ci-steps gives a source a share only while
/// its two brackets cover at most a quarter of its interval (perf_bounds_share).
/// Each bracket is one awake-clock read plus one PSI read: ~100 ms measured on
/// 2026-11-27 at host pressure 43 % (host-suspended's python; 30-50 ms calm).
/// Allowing 10x that, 1 s a bracket, a source's two brackets take 2 s. The
/// host's interval is the binding one (the cgroup's holds it, with as many
/// brackets): the run plus its 2 s of brackets, which must be at least 4 x 2 s,
/// so the run must be at least 6 s.
#[cfg(target_os = "linux")]
const SHARE_RUN_S: u64 = 6;

/// ⟨TLS-108, TLS-149⟩ The step's run with this cgroup's stall total moved by
/// `stalled_us` and the host's by `host_stalled_us` (its avg60 calm) while the
/// stand-in sleeps `run_s` s, the suspended reading moved by `slept_s`; the
/// stand-in then exits `rc`.
#[cfg(target_os = "linux")]
fn perf_bounds_with_load(
    stalled_us: u64,
    host_stalled_us: u64,
    slept_s: u64,
    run_s: u64,
    rc: i32,
) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().unwrap();
    let pressure = dir.path().join("cpu.pressure");
    let host = dir.path().join("host.pressure");
    let suspended = dir.path().join("suspended");
    std::fs::write(&pressure, pressure_line(1000)).unwrap();
    std::fs::write(&host, host_pressure_line("1.00", 5000)).unwrap();
    std::fs::write(&suspended, "100").unwrap();
    let body = format!(
        "sleep {run_s}\nprintf '%s' '{}' > '{}'\nprintf '%s' '{}' > '{}'\necho {} > '{}'\nexit {rc}",
        pressure_line(1000 + stalled_us),
        pressure.display(),
        host_pressure_line("1.00", 5000 + host_stalled_us),
        host.display(),
        100 + slept_s,
        suspended.display()
    );
    perf_bounds_step(
        dir.path(),
        &body,
        &[
            ("CI_STEPS_CPU_PRESSURE_FILE", pressure.as_os_str()),
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CDO_HOST_SUSPENDED_FILE", suspended.as_os_str()),
        ],
    )
}

/// ⟨TLS-108⟩ A run under load is labelled, never hidden and never excused: 60 %
/// of the run stalled is above 15 % (UNDER LOAD); 1 % is below (the share is
/// printed, no label); the binary's exit (0) stays the verdict either way.
/// (TLS-149: runs of SHARE_RUN_S, stalls scaled to them.)
///
/// Mutation (2026-11-20): the share compared the wrong way (`<`) -> no "UNDER
/// LOAD" at 600 ms (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_labels_load() {
    let (code, text) = perf_bounds_with_load(SHARE_RUN_S * 600_000, 0, 0, SHARE_RUN_S, 0);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("exit 0; UNDER LOAD: this cgroup's CPU stall share was "),
        "{text}"
    );
    let (code, text) = perf_bounds_with_load(SHARE_RUN_S * 10_000, 0, 0, SHARE_RUN_S, 0);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("UNDER LOAD"), "{text}");
    assert!(text.contains("(this cgroup's CPU stall share "), "{text}");
}

/// ⟨TLS-108⟩ A suspend during the run is labelled SUSPENDED (as cdo-speed labels
/// it), and the stall share is of AWAKE time: 24 % of SHARE_RUN_S stalled in a
/// run of SHARE_RUN_S + 4 s with 4 s asleep is 24 % of the awake time (UNDER
/// LOAD), though only 14.4 % of the wall time. With no awake time over the run
/// there is no share, and it says so. (TLS-149: the awake time is
/// scripts/awake-clock's; CDO_HOST_SUSPENDED_FILE fakes its suspend too; the
/// awake part of the run is SHARE_RUN_S.) The share is over the run plus its
/// four clock brackets: 1.44 s stays above 15 % up to a 9.6 s interval, so the
/// brackets may take 3.6 s together (~0.11 s each measured; Fable r1).
///
/// Mutation (2026-11-20): the share taken over wall time (`awake_us` =
/// `wall_us`) -> no "UNDER LOAD" (red); restored, green. Again on 2026-11-27
/// (TLS-149, 24 %): this cgroup's share given `wall_us` as its interval -> FAILED
/// ("this cgroup's CPU stall share was 14 %", no label); restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_labels_a_suspend() {
    // TLS-190: a suspend in the window makes the run VOID (66), pass or fail;
    // the labels stay.
    let (code, text) = perf_bounds_with_load(SHARE_RUN_S * 240_000, 0, 4, SHARE_RUN_S + 4, 0);
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.contains("exit 0; VOID: host suspended 4 s (clock: +4 s): nothing is judged; re-run;"),
        "{text}"
    );
    assert!(
        text.contains("SUSPENDED: the host slept 4 s during the timing"),
        "{text}"
    );
    assert!(text.contains("UNDER LOAD: "), "share of awake time: {text}");
    let (code, text) = perf_bounds_with_load(0, 0, 5, 1, 0);
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.contains("(load not checked: no awake time measured over the run)")
            && text.contains("SUSPENDED: the host slept 5 s during the timing"),
        "{text}"
    );
}

/// ⟨TLS-190⟩ The stand-in appends a suspend line to the fake host suspend log
/// (CDO_SLEEP_LOG, kraken's format), `ago` seconds before now; the clock is held
/// flat (CDO_HOST_SUSPENDED_FILE), so the log alone decides. Exits `rc`.
#[cfg(target_os = "linux")]
fn perf_bounds_with_sleep_line(
    ago: Option<u64>,
    rc: i32,
    extra: &[(&str, &std::ffi::OsStr)],
) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().unwrap();
    let (log, clock) = (dir.path().join("sleep.jsonl"), dir.path().join("suspended"));
    std::fs::write(&clock, "100").unwrap();
    // A suspend months before: the log is then readable, the window not in it.
    std::fs::write(
        &log,
        "{\"suspended\":\"2026-01-01T00:00:00Z\",\"resumed\":\"2026-01-01T00:30:00Z\",\"seconds\":1800,\"kind\":\"suspend\"}\n",
    )
    .unwrap();
    let line = match ago {
        Some(a) => format!(
            "t=$(date -u -d @$(( $(date +%s) - {a} )) +%Y-%m-%dT%H:%M:%SZ)\n\
             printf '{{\"suspended\":\"%s\",\"resumed\":\"%s\",\"seconds\":0,\"kind\":\"hibernate\"}}\\n' \"$t\" \"$t\" >> '{}'\n",
            log.display()
        ),
        None => String::new(),
    };
    let mut env: Vec<(&str, &std::ffi::OsStr)> = vec![
        ("CDO_SLEEP_LOG", log.as_os_str()),
        ("CDO_HOST_SUSPENDED_FILE", clock.as_os_str()),
    ];
    env.extend_from_slice(extra);
    perf_bounds_step(dir.path(), &format!("{line}exit {rc}"), &env)
}

/// ⟨TLS-190⟩ perf-bounds is VOID (66) whenever a host suspend overlaps its
/// timing, pass or fail: the binary failing (101) or passing (0) with a
/// suspend line inside the run. A suspend outside the run leaves the 101 a
/// failure. A 66 from the binary itself, with no suspend, is a FAIL (1), never
/// a VOID it did not decide. The window starts before the calm wait: a suspend
/// that ended 10 s before the binary started (during a 20 s calm wait on a
/// loaded host; 10 s keeps it far beyond PAD's 2 s from a binary-only window,
/// whatever the load) is VOID too (the first tests after a resume run cold).
/// The "outside" suspend is months before the run.
///
/// Planned proofs: `perf_bounds_suspend_verdict` returning the binary's code
/// on an overlap only when it is non-zero (`prc != 0` restored) -> the passing
/// case exits 0 (red); a bare 66 trusted -> exit 66 (red); the window token
/// taken just before the binary instead of before the waits -> the calm-wait
/// case exits 0 (red).
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_is_void_on_a_suspend_in_its_window() {
    let (code, text) = perf_bounds_with_sleep_line(Some(0), 101, &[]);
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.contains("exit 101; VOID: host suspended 0 s (log: ")
            && text.contains(" hibernate): nothing is judged; re-run;"),
        "{text}"
    );
    // ⟨TLS-261 r2⟩ The VOID line is the run's one verdict (no trap line after it).
    assert_eq!(
        verdict_lines(&text),
        ["ci-steps: VOID at 'perf-bounds'"],
        "{text}"
    );

    let (code, text) = perf_bounds_with_sleep_line(Some(0), 0, &[]);
    assert_eq!(code, Some(66), "a pass voids too: {text}");
    assert!(text.contains("exit 0; VOID: host suspended"), "{text}");

    let (code, text) = perf_bounds_with_sleep_line(None, 101, &[]);
    assert_eq!(code, Some(101), "{text}");
    assert!(!text.contains("VOID"), "{text}");

    let (code, text) = perf_bounds_with_sleep_line(None, 66, &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("(the binary's own exit 66 is no VOID: FAIL)") && !text.contains("VOID at"),
        "{text}"
    );

    // A loaded host: the calm wait runs its 20 s; the suspend ended 10 s
    // before the binary (far more than PAD before it), inside the wait.
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    std::fs::write(&host, host_pressure_line("90.00", 5000)).unwrap();
    let (code, text) = perf_bounds_with_sleep_line(
        Some(10),
        0,
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CDO_SPEED_CALM_WAIT_S", "20".as_ref()),
            ("CDO_SPEED_CALM_POLL_S", "1".as_ref()),
        ],
    );
    assert_eq!(code, Some(66), "the window covers the calm wait: {text}");
}

/// ⟨TLS-149⟩ Other projects' load, as in TLS-122's landing (this cgroup 3 %, the
/// host's avg300 36 %): the host's stall share over the run is printed beside
/// this cgroup's, and above 15 % it labels the verdict UNDER LOAD. The failure
/// stays a failure (the binary's 101 is the step's). A calm host: both shares,
/// no label.
///
/// Proof (2026-11-27): the host's `perf_bounds_share` call commented out of
/// `run_perf_bounds` -> FAILED ("no host share": the line gave only this
/// cgroup's 2 %); restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_labels_host_load() {
    let timing = |text: &str| {
        text.lines()
            .find(|l| l.starts_with("ci-steps: perf-bounds timing: "))
            .unwrap_or_else(|| panic!("no timing line: {text}"))
            .to_string()
    };
    // Runs of SHARE_RUN_S: this cgroup 3 %, the host 60 %, then both 3 %.
    let (code, text) = perf_bounds_with_load(
        SHARE_RUN_S * 30_000,
        SHARE_RUN_S * 600_000,
        0,
        SHARE_RUN_S,
        101,
    );
    assert_eq!(code, Some(101), "a failure stays one: {text}");
    let line = timing(&text);
    let (own, host) = line
        .split_once("; the host's CPU stall share was ")
        .unwrap_or_else(|| panic!("no host share: {line}"));
    assert!(
        own.contains("exit 101; UNDER LOAD: this cgroup's CPU stall share was ")
            && !own.contains("above"),
        "{line}"
    );
    assert!(host.ends_with("% (above 15 %)"), "{line}");
    let (code, text) = perf_bounds_with_load(
        SHARE_RUN_S * 30_000,
        SHARE_RUN_S * 30_000,
        0,
        SHARE_RUN_S,
        0,
    );
    assert_eq!(code, Some(0), "{text}");
    let line = timing(&text);
    assert!(!line.contains("UNDER LOAD"), "{line}");
    assert!(
        line.contains("exit 0; (this cgroup's CPU stall share was ")
            && line.contains("; the host's CPU stall share was "),
        "{line}"
    );
}

/// ⟨TLS-149⟩ Before the timing, inside its hold, the step waits for the host's
/// `some avg60` to fall to 15 % (cdo-speed's TLS-76 admission, its knobs):
/// - calm only once the host falls from 15.01 % to 15.00 % ("at most", as
///   cdo-speed): the fixture flips only after the step said it was waiting,
///   with its slot hold marked timed and the binary not yet started; the
///   binary runs after "calm enough";
/// - the host stays loaded, with a poll far longer than the wait (600 s
///   against 5 s): the nap it asks for, said in the log, is cut to the budget
///   left; then it runs, UNDER LOAD in the verdict, and the binary's exit stays
///   the step's;
/// - the source goes while it waits, or is missing from the start: it runs,
///   said "calm not known", never "calm";
/// - with no slot (a CI runner: no shared host) it does not wait, and says so.
///
/// Every run has a watchdog (300 s: it covers the slot's acquire too, and costs
/// nothing unless something hangs): a wait that does not end fails the test.
///
/// Proof (2026-11-27): the `perf_bounds_wait_calm` call commented out of
/// `run_perf_bounds` -> FAILED (no "is above 15 %: waiting" line: the binary ran
/// at once); restored -> passed. The nap cut: the cut branch napping the whole
/// 600 s poll (its log line kept) -> FAILED ("watchdog: the step ran past
/// 300 s"); restored -> passed. "At most": `<=` made `<` -> FAILED (15.00 % never
/// calm: no "calm enough after"); restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_waits_for_a_calm_host() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    // This cgroup's stalls held still: its share is 0 %, whatever the real load.
    let own = dir.path().join("cpu.pressure");
    std::fs::write(&own, pressure_line(1000)).unwrap();
    let ran = dir.path().join("ran");
    let body = format!("touch '{}'; echo stand-in ran", ran.display());
    // Renamed into place: a reader never sees a half-written file.
    let set_host = |avg60: &str| {
        let tmp = host.with_extension("tmp");
        std::fs::write(&tmp, host_pressure_line(avg60, 0)).unwrap();
        std::fs::rename(&tmp, &host).unwrap();
    };
    let env = |wait: &'static str, poll: &'static str| {
        vec![
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CI_STEPS_CPU_PRESSURE_FILE", own.as_os_str()),
            ("CDO_SPEED_CALM_WAIT_S", wait.as_ref()),
            ("CDO_SPEED_CALM_POLL_S", poll.as_ref()),
        ]
    };
    let slot_status = || {
        let mut cmd = crate::clean_env::command("bash");
        let out = private_slot(&mut cmd, dir.path())
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot"))
            .arg("status")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    };

    // Calm at 15.00, not at 15.01; the binary waits for it.
    set_host("15.01");
    let mut run = PerfBoundsRun::spawn(dir.path(), &body, &env("60", "0.2"));
    run.wait_for(
        "host CPU pressure 15.01 % (avg60) is above 15 %: waiting (up to 60 s)",
        300,
    );
    let status = slot_status();
    assert!(status.contains("timed by perf-bounds"), "{status}");
    assert!(!ran.exists(), "the binary ran during the wait");
    set_host("15.00");
    let (code, text) = run.finish(300);
    assert_eq!(code, Some(0), "{text}");
    let at = |s: &str| {
        text.find(s)
            .unwrap_or_else(|| panic!("missing {s:?}: {text}"))
    };
    assert!(
        at("is above 15 %: waiting") < at("host CPU pressure 15.00 % (avg60), calm enough after ")
            && at("calm enough after ") < at("stand-in ran"),
        "{text}"
    );
    assert!(!text.contains("UNDER LOAD"), "{text}");

    // Stays loaded; a 600 s poll is cut to what is left of the 5 s budget (the
    // nap asked for is in the log). 5 s, not 1 s: the first look alone took
    // 0.12 s on a loaded host, and must end inside the budget (Fable r1).
    set_host("40.00");
    let (code, text) = PerfBoundsRun::spawn(dir.path(), "exit 7", &env("5", "600")).finish(300);
    assert_eq!(code, Some(7), "{text}");
    let nap: f64 = text
        .split_once("the next look is cut to the ")
        .and_then(|(_, rest)| rest.split_once(" s left of the wait (poll 600 s)"))
        .unwrap_or_else(|| panic!("no cut nap: {text}"))
        .0
        .parse()
        .unwrap();
    assert!(nap <= 5.0, "the nap is more than the budget: {text}");
    assert!(
        text.contains("(avg60) stayed above 15 % for ")
            && text.contains("running anyway, UNDER LOAD"),
        "{text}"
    );
    assert!(
        text.contains("exit 7; UNDER LOAD: ")
            && text.contains(
                "the host's CPU pressure (avg60) stayed above 15 % for the whole 5 s wait before the run"
            ),
        "{text}"
    );

    // The source goes while it waits.
    set_host("40.00");
    let mut run = PerfBoundsRun::spawn(dir.path(), &body, &env("60", "0.2"));
    run.wait_for("is above 15 %: waiting", 300);
    std::fs::remove_file(&host).unwrap();
    let (code, text) = run.finish(300);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("host CPU pressure not readable any more (")
            && text.contains("running, calm not known"),
        "{text}"
    );
    assert!(
        text.contains("the host's CPU pressure was not readable before the run: calm not known")
            && text.contains("the host's CPU stall share not readable"),
        "{text}"
    );
    assert!(!text.contains("UNDER LOAD"), "{text}");

    // Missing from the start (the file is still gone).
    let (code, text) = PerfBoundsRun::spawn(dir.path(), "true", &env("60", "0.2")).finish(300);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        // The step's own wait line (cdo-slot says "waiting" for its hold too).
        text.contains("no host CPU pressure readable (")
            && !text.contains("is above 15 %: waiting"),
        "{text}"
    );

    // No slot: no wait.
    set_host("40.00");
    let mut ci = env("60", "0.2");
    ci.push(("GITHUB_ACTIONS", "true".as_ref()));
    ci.push(("RUNNER_ENVIRONMENT", "github-hosted".as_ref()));
    let (code, text) = PerfBoundsRun::spawn(dir.path(), "true", &ci).finish(300);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("no CDO slot held (a GitHub-hosted runner): no calm wait"),
        "{text}"
    );
    assert!(
        !text.contains("is above 15 %: waiting"),
        "no wait on a CI runner: {text}"
    );
}

/// ⟨TLS-149⟩ A PSI field is read whole (review r2, sol): `avg60=10junk` is no
/// reading (the wait says "calm not known", never "calm"), and `total=123junk`
/// (the host's) or `total=5junk` (this cgroup's) is no counter, so no share.
///
/// Proof (2026-11-27): the `$` anchor dropped from `psi_hundredths` -> FAILED
/// ("host CPU pressure 10junk % (avg60): calm"); restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_reads_psi_fields_whole() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    let own = dir.path().join("cpu.pressure");
    std::fs::write(
        &host,
        "some avg10=0.00 avg60=10junk avg300=0.00 total=123junk\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
    )
    .unwrap();
    std::fs::write(
        &own,
        "some avg10=0.00 avg60=0.00 avg300=0.00 total=5junk\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
    )
    .unwrap();
    let (code, text) = PerfBoundsRun::spawn(
        dir.path(),
        "true",
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CI_STEPS_CPU_PRESSURE_FILE", own.as_os_str()),
        ],
    )
    .finish(300);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        // Not "(avg60): calm": the label's "...: calm not known" is expected.
        text.contains("no host CPU pressure readable (") && !text.contains("(avg60): calm"),
        "{text}"
    );
    assert!(
        text.contains("this cgroup's CPU stall share not readable")
            && text.contains("the host's CPU stall share not readable"),
        "{text}"
    );
}

/// ⟨TLS-149⟩ Each share has its own interval (review r2, sol). A run of
/// SHARE_RUN_S (6 s); then a host reading held ~3 s (a FIFO its writer fills
/// late; under psi_some's 5 s cut) while this cgroup stalls 1 s:
/// - the host gets no share: its brackets (~3 s and more) cover more than a
///   quarter of its interval (~9 s), and a slower clock only widens them;
/// - this cgroup's share is over its own interval (~9 s or more: at most ~11 %),
///   not over the 6 s run (~17 %, UNDER LOAD made by the slow reading).
///
/// Proof (2026-11-27): this cgroup's share given the run's interval (`c3 - c2`
/// for both bounds) -> FAILED ("this cgroup's CPU stall share was 16 % (above
/// 15 %)", UNDER LOAD; the host's readings took 3040 ms of its 9078 ms);
/// restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_aligns_each_share_to_its_own_readings() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    let own = dir.path().join("cpu.pressure");
    std::fs::write(&host, host_pressure_line("1.00", 5000)).unwrap();
    std::fs::write(&own, pressure_line(1000)).unwrap();
    // The run, then the host file becomes a FIFO whose writer waits 3 s, stalls
    // this cgroup 1 s meanwhile, then gives the host's line.
    let body = format!(
        "sleep {SHARE_RUN_S}\nrm -f '{h}'\nmkfifo '{h}'\n\
         (sleep 3; printf '%s' '{own_line}' > '{o}'; printf '%s' '{host_line}' > '{h}') >/dev/null 2>&1 &\n\
         exit 0",
        h = host.display(),
        o = own.display(),
        own_line = pressure_line(1000 + 1_000_000),
        host_line = host_pressure_line("1.00", 5000),
    );
    let (code, text) = PerfBoundsRun::spawn(
        dir.path(),
        &body,
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CI_STEPS_CPU_PRESSURE_FILE", own.as_os_str()),
        ],
    )
    .finish(300);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("UNDER LOAD"), "{text}");
    assert!(
        text.contains("(this cgroup's CPU stall share was ")
            && text.contains("the host's CPU stall share not available: its readings took "),
        "{text}"
    );
}

/// ⟨TLS-149⟩ A failed clock reading gives no share (review r3, sol; Fable r1).
/// awake-clock keeps the last time on a failed read (its first two in a row),
/// so a failed c4 would read as c3: the host's interval would lose the slow
/// reading while its stall kept it. Here only c4 fails, ordered by the FIFOs, not
/// by sleeps (review r4, sol): after a SHARE_RUN_S run the host's last reading
/// is a FIFO; its writer's open returns only once the step has opened it to
/// read (past c3), and only then breaks the suspended reading (the fake clock's
/// source), holds the reading ~2 s (the slow read) and gives it. This cgroup's
/// last reading is a second FIFO; its writer's open returns only once the step
/// has passed c4, and only then mends the clock and gives it, so c5 is good.
/// The host stalled 1.5 s: ~25 % of the run alone. Both shares that use c4 are
/// not available, there is no UNDER LOAD, and the exit (5) stays the binary's.
///
/// Proof (2026-11-27): the `awake_fails` line dropped from `perf_bounds_clock`
/// -> FAILED ("the host's CPU stall share was 23 % (above 15 %)", UNDER LOAD);
/// restored -> passed. Again with the FIFO handshakes: FAILED (22 %, UNDER
/// LOAD); restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_gives_no_share_from_a_failed_clock_reading() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    let own = dir.path().join("cpu.pressure");
    let suspended = dir.path().join("suspended");
    std::fs::write(&host, host_pressure_line("1.00", 5000)).unwrap();
    std::fs::write(&own, pressure_line(1000)).unwrap();
    std::fs::write(&suspended, "100").unwrap();
    let body = format!(
        "sleep {SHARE_RUN_S}\nrm -f '{h}' '{o}'\nmkfifo '{h}' '{o}'\n\
         (exec 3>'{h}'; echo bad > '{s}'; sleep 2; printf '%s' '{host_line}' >&3; exec 3>&-; \
          exec 4>'{o}'; echo 100 > '{s}'; printf '%s' '{own_line}' >&4; exec 4>&-) >/dev/null 2>&1 &\n\
         exit 5",
        h = host.display(),
        o = own.display(),
        s = suspended.display(),
        host_line = host_pressure_line("1.00", 5000 + 1_500_000),
        own_line = pressure_line(1000),
    );
    let (code, text) = PerfBoundsRun::spawn(
        dir.path(),
        &body,
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CI_STEPS_CPU_PRESSURE_FILE", own.as_os_str()),
            ("CDO_HOST_SUSPENDED_FILE", suspended.as_os_str()),
        ],
    )
    .finish(300);
    assert_eq!(code, Some(5), "the exit stays the binary's: {text}");
    assert!(
        text.contains("the host's CPU stall share not available: a clock reading failed (c4)")
            && text.contains(
                "this cgroup's CPU stall share not available: a clock reading failed (c4)"
            ),
        "{text}"
    );
    assert!(!text.contains("UNDER LOAD"), "{text}");
}

/// ⟨TLS-149⟩ With no awake clock (awake-clock falls back to wall time: here
/// host-suspended cannot read its file), nothing is called an awake share, and
/// the wait says it counts wall time, its timeout too (review r2, sol).
///
/// Proof (2026-11-27): the `perf_clock_wall` branch made `if false` -> FAILED
/// (shares computed on wall time); restored -> passed.
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_says_when_the_awake_clock_fails() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    std::fs::write(&host, host_pressure_line("40.00", 5000)).unwrap();
    let (code, text) = PerfBoundsRun::spawn(
        dir.path(),
        "exit 3",
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CDO_SPEED_CALM_WAIT_S", "0.5".as_ref()),
            ("CDO_SPEED_CALM_POLL_S", "0.1".as_ref()),
            (
                "CDO_HOST_SUSPENDED_FILE",
                dir.path().join("no-such-file").as_os_str(),
            ),
        ],
    )
    .finish(300);
    assert_eq!(code, Some(3), "{text}");
    assert!(
        text.contains("the awake clock cannot be read: this wait counts wall time")
            && text.contains("(wall time: no awake clock): running anyway, UNDER LOAD"),
        "{text}"
    );
    assert!(
        text.contains(
            "exit 3; UNDER LOAD: CPU stall shares not available: the awake clock could not be read (wall time only)"
        ) && text.contains("before the run (wall time: no awake clock)")
            && !text.contains("CPU stall share was"),
        "{text}"
    );
}

/// ⟨TLS-149⟩ The wait's knobs are finite decimal seconds, read in base 10 (`08`
/// is eight, never a bash octal error); anything else is refused before the
/// slot is taken (review r1, sol).
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_checks_its_wait_knobs() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host.pressure");
    std::fs::write(&host, host_pressure_line("3.00", 0)).unwrap();
    let (code, text) = perf_bounds_step(
        dir.path(),
        "true",
        &[
            ("CDO_SPEED_HOST_PRESSURE_FILE", host.as_os_str()),
            ("CDO_SPEED_CALM_WAIT_S", "08".as_ref()),
            ("CDO_SPEED_CALM_POLL_S", "09.5".as_ref()),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("host CPU pressure 3.00 % (avg60): calm") && !text.contains("base"),
        "{text}"
    );
    for (var, bad) in [
        ("CDO_SPEED_CALM_WAIT_S", "inf"),
        ("CDO_SPEED_CALM_WAIT_S", "1e3"),
        ("CDO_SPEED_CALM_POLL_S", "0"),
        ("CDO_SPEED_CALM_POLL_S", "-1"),
    ] {
        let (code, text) =
            perf_bounds_step(dir.path(), "echo stand-in ran", &[(var, bad.as_ref())]);
        assert_eq!(code, Some(1), "{var}={bad}: {text}");
        assert!(text.contains("must be finite decimal seconds"), "{text}");
        assert!(
            !text.contains("taken by perf-bounds") && !text.contains("stand-in ran"),
            "{var}={bad}: {text}"
        );
    }
}

/// ⟨TLS-149⟩ perf-bounds waits and labels with cdo-speed's limits (TLS-76), not
/// its own: the threshold and the wait and poll defaults are the same values.
#[test]
fn perf_bounds_shares_cdo_speeds_calm_limits() {
    let read = |f: &str| {
        std::fs::read_to_string(format!("{}/scripts/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    };
    let (speed, steps) = (read("cdo-speed"), read("ci-steps"));
    let default = |var: &str| {
        let key = format!("os.environ.get(\"{var}\", \"");
        let rest = &speed[speed
            .find(&key)
            .unwrap_or_else(|| panic!("cdo-speed: {key}"))
            + key.len()..];
        rest[..rest.find('"').unwrap()].to_string()
    };
    for (var, ours) in [
        (
            "CDO_SPEED_CALM_PRESSURE",
            "\nPERF_BOUNDS_LOADED_SHARE=".to_string(),
        ),
        (
            "CDO_SPEED_CALM_WAIT_S",
            "${CDO_SPEED_CALM_WAIT_S:-".to_string(),
        ),
        (
            "CDO_SPEED_CALM_POLL_S",
            "${CDO_SPEED_CALM_POLL_S:-".to_string(),
        ),
    ] {
        let want = format!("{ours}{}", default(var));
        let end = if ours.starts_with('\n') { "\n" } else { "}" };
        assert!(
            steps.contains(&format!("{want}{end}")),
            "ci-steps lacks {want:?}{end:?} (cdo-speed's {var} default)"
        );
    }
}

/// ⟨TLS-108⟩ The parked skip cannot hide a real build (review r2, sol and Fable):
/// - a queue ticket whose PID is alive but whose start time is not that
///   process's (a dead waiter's reused PID) parks nothing: the build script
///   under that PID still counts;
/// - a parked waiter whose own process has an exact build NAME (as cargo or
///   rustc would) still counts: only build scripts can be parked.
///
/// Both refuse the timing (exit 1, "timed nothing").
///
/// Mutations (2026-11-20, each restored, green): the ticket's start time not
/// checked -> the first case times (red); the script-only condition dropped ->
/// the second case times (red).
#[cfg(target_os = "linux")]
#[test]
fn perf_bounds_parked_skip_hides_no_real_build() {
    let dir = tempfile::tempdir().unwrap();
    let slot = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");
    let holder = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(std::process::Command::new("sleep").arg("600"))
            .spawn()
            .unwrap(),
    );
    let mut acquire = crate::clean_env::command("bash");
    let held = private_slot(&mut acquire, dir.path())
        .args([slot, "acquire", "land", "test landing", "--bind"])
        .arg(holder.0.id().to_string())
        .env("CDO_SLOT_TOKEN", "tok-108s")
        .output()
        .unwrap();
    assert!(held.status.success(), "{held:?}");

    // 1. A live build script under a forged ticket with the wrong start time.
    let script_name = format!("t108s{}", std::process::id());
    let script = dir.path().join(&script_name);
    std::fs::write(&script, "read -t 600 _ || true\n").unwrap();
    let live = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
            .arg(&script)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let queue = dir.path().join("slot").join("queue");
    std::fs::create_dir_all(&queue).unwrap();
    let forged = queue.join(format!("00000000000000000001.{}", live.0.id()));
    std::fs::write(&forged, format!("{} 1 \n", live.0.id())).unwrap();
    let (code, text) = perf_bounds_step(
        dir.path(),
        "true",
        &[
            ("CDO_SLOT_TOKEN", "tok-108s".as_ref()),
            ("CDO_SLOT_BUILD_SCRIPTS", script_name.as_ref()),
            ("CDO_SLOT_TIMED_WAIT_S", "1".as_ref()),
        ],
    );
    drop(live);
    let _ = std::fs::remove_file(&forged);
    assert_eq!(code, Some(1), "a stale ticket parked a live script: {text}");
    assert!(text.contains(&format!("({script_name})")), "{text}");

    // 2. A parked waiter whose own process has an exact build name.
    let fake_name = format!("t108n{}", std::process::id());
    let fake = dir.path().join(&fake_name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let mut park = crate::clean_env::command(&fake);
    let parked = crate::cdo_slot::Reap(
        private_slot(&mut park, dir.path())
            .args([
                "-c",
                &format!("bash '{slot}' acquire lane 'queued' --wait --bind $$; sleep 600"),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    // Its ticket in the queue (the forged one is gone): it is parked.
    let start = std::time::Instant::now();
    while std::fs::read_dir(&queue).map_or(true, |mut d| d.next().is_none()) {
        // A hang guard only (TLS-150: 30 s is no property; 120 s as this
        // file's other hang guards).
        assert!(start.elapsed().as_secs() < 120, "the waiter never queued");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (code, text) = perf_bounds_step(
        dir.path(),
        "true",
        &[
            ("CDO_SLOT_TOKEN", "tok-108s".as_ref()),
            ("CDO_SLOT_BUILD_NAMES", fake_name.as_ref()),
            ("CDO_SLOT_TIMED_WAIT_S", "1".as_ref()),
        ],
    );
    drop(parked);
    drop(holder);
    assert_eq!(code, Some(1), "a parked build name was skipped: {text}");
    assert!(text.contains(&format!("({fake_name})")), "{text}");
}

/// Set in the child `scripts_see_none_of_the_callers_environment` starts.
#[cfg(target_os = "linux")]
const ENV_PROBE: &str = "TLS115_ENV_PROBE";

/// ⟨TLS-115⟩ The scripts these tests run see none of the caller's environment
/// (`crate::clean_env`): this test runs `env_probe_child` again in a child of
/// this test binary with a polluted environment (as a landing's or a
/// developer's shell would be): `CDO_SLOT_OWNER=leaked`,
/// `CDO_GATE_LANE2_CPUS=99` and a `BASH_ENV` that appends to `<itself>.ran`
/// (its own path from `BASH_SOURCE`: no path written into shell source).
/// The child first shows the marker works (a plain `bash -c true` with the
/// inherited environment writes it: the positive control), removes it, then
/// runs two script calls the way the tests here do: `ci-steps perf-bounds`
/// (its slot owner must be its own `perf-bounds`) and `cdo-gate --layout` on a
/// fake host of 22 equal CPUs with a stub `taskset` first on PATH (so it runs
/// on any host; lane 2 must get the default last 6, not "any" from a count of
/// 99). Last, no bash may have read the `BASH_ENV`.
///
/// Proofs (2026-11-23), each one name added to `crate::clean_env`'s pass list
/// so only its own assert can go red, restored -> passed:
/// - `"BASH_ENV"` -> FAILED only at the marker assert ("a script's bash read
///   the caller's BASH_ENV");
/// - `"CDO_SLOT_OWNER"` -> FAILED at "the caller's CDO_SLOT_OWNER reached
///   ci-steps" (taken by leaked);
/// - `"CDO_GATE_LANE2_CPUS"` -> FAILED at "the caller's CDO_GATE_LANE2_CPUS
///   reached cdo-gate" (lane 2 on CPUs any).
///
/// And a real test: `speed_gate_fails_when_a_timed_call_fails` with its
/// `crate::clean_env::command("python3")` made a plain `Command::new` (its form
/// before TLS-115) and `CDO_SLOT_OWNER=leaked` exported -> FAILED ("cdo-slot:
/// taken by leaked (cdo-speed timing)"); restored, it passes.
#[cfg(target_os = "linux")]
#[test]
fn scripts_see_none_of_the_callers_environment() {
    let dir = tempfile::tempdir().unwrap();
    let bash_env = dir.path().join("bash-env");
    std::fs::write(&bash_env, "echo leaked >> \"${BASH_SOURCE[0]}.ran\"\n").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "gate_scripts::env_probe_child",
            "--exact",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(ENV_PROBE, "1")
        .env("CDO_SLOT_OWNER", "leaked")
        .env("CDO_GATE_LANE2_CPUS", "99")
        .env("BASH_ENV", &bash_env)
        // TLS-178: the caller's value never reaches a script; the child's own does.
        .env("CDO_SLOT_TEST_KEEPER_OWNER", "1.1")
        .output()
        .expect("spawn the test binary");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "the child ran the probe: {text}");
    assert!(text.contains("env probe: ran"), "{text}");
}

/// ⟨TLS-160⟩ A script started through `clean_env` with no slot folder of its
/// own never reaches the tentacle's real slot (cdo-slot's default
/// /work/.al-sem/cdo-slot): the folder it resolves, exactly as cdo-slot does
/// (`realpath -m "${CDO_SLOT_DIR:-/work/.al-sem/cdo-slot}"`), is this test
/// process's private throwaway folder (a directory, mode 0700), and it runs
/// with no memory floor.
///
/// Mutations (2026-11-28): the `CDO_SLOT_DIR` line dropped from `clean_env`
/// -> the script resolves /work/.al-sem/cdo-slot (red); restored, green.
#[cfg(target_os = "linux")]
#[test]
fn a_script_without_its_own_slot_never_reaches_the_real_one() {
    use std::os::unix::fs::PermissionsExt;
    let out = crate::clean_env::command("bash")
        .args([
            "-c",
            "realpath -m \"${CDO_SLOT_DIR:-/work/.al-sem/cdo-slot}\"; printf %s \"$CDO_SLOT_MEM_MIN_GB\"",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (resolved, floor) = text.split_once('\n').unwrap_or((&text, ""));
    let private = crate::clean_env::throwaway_slot();
    assert_eq!(
        std::path::Path::new(resolved),
        private,
        "the slot folder a script resolves: {text:?}"
    );
    let meta = std::fs::metadata(&private).unwrap();
    assert!(meta.is_dir(), "{private:?}");
    assert_eq!(meta.permissions().mode() & 0o777, 0o700, "{private:?}");
    assert_eq!(floor, "0", "the memory floor a script sees: {text:?}");
}

/// The child half of `scripts_see_none_of_the_callers_environment`; nothing
/// outside it (no `TLS115_ENV_PROBE`).
#[cfg(target_os = "linux")]
#[test]
fn env_probe_child() {
    if std::env::var_os(ENV_PROBE).is_none() {
        return;
    }
    let bash_env = std::env::var_os("BASH_ENV").expect("the parent sets BASH_ENV");
    let mut marker = bash_env.clone();
    marker.push(".ran");
    let marker = std::path::PathBuf::from(marker);
    let dir = tempfile::tempdir().unwrap();

    // Positive control: bash with the fixture's BASH_ENV writes the marker. A
    // clean environment plus that one variable: an inherited POSIXLY_CORRECT
    // makes bash skip BASH_ENV (review r2, sol).
    let control = crate::clean_env::command("bash")
        .env("BASH_ENV", &bash_env)
        .args(["-c", "true"])
        .status()
        .unwrap();
    assert!(control.success());
    assert!(marker.exists(), "control: the BASH_ENV wrote no marker");
    std::fs::remove_file(&marker).unwrap();

    let (code, text) = perf_bounds_step(dir.path(), &status_from_inside(), &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("cdo-slot: taken by perf-bounds (perf-bounds timing)"),
        "the caller's CDO_SLOT_OWNER reached ci-steps: {text}"
    );

    // `--layout` only asks whether `taskset` exists (`command -v`): a stub
    // makes the layout half run on a host without one.
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("taskset"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("taskset"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let sys = dir.path().join("sys");
    for c in 0..22 {
        let f = sys.join(format!("cpu{c}/cpufreq"));
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("cpuinfo_max_freq"), "4800000\n").unwrap();
    }
    std::fs::write(sys.join("online"), "0-21\n").unwrap();
    std::fs::write(
        sys.join("status"),
        "Name:\tbash\nCpus_allowed_list:\t0-21\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("meminfo"), "MemAvailable: 62914560 kB\n").unwrap();
    std::fs::write(dir.path().join("memory.max"), "max\n").unwrap();
    let out = crate::clean_env::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
        .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
        .arg("--layout")
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("HOME", dir.path())
        .env("CDO_GATE_MEMINFO", dir.path().join("meminfo"))
        .env("CDO_GATE_CGROUP", dir.path())
        .env("CDO_GATE_LAYOUT", "parallel")
        .env("CDO_GATE_PROC_STATUS", sys.join("status"))
        .env("CDO_GATE_SYS_CPU", &sys)
        .output()
        .expect("spawn bash scripts/cdo-gate --layout");
    let got = String::from_utf8_lossy(&out.stdout);
    assert!(
        got.contains("lane 2 on CPUs 16,17,18,19,20,21 "),
        "the caller's CDO_GATE_LANE2_CPUS reached cdo-gate: {got}"
    );
    assert!(
        !marker.exists(),
        "a script's bash read the caller's BASH_ENV: {:?}",
        std::fs::read_to_string(&marker)
    );

    // ⟨TLS-178⟩ cdo-slot's keeper hook: exactly this probing process's
    // `<pid>.<start>` (read here from /proc, not through clean_env's helper),
    // never the caller's `1.1`.
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let start = stat
        .rsplit_once(") ")
        .unwrap()
        .1
        .split(' ')
        .nth(19)
        .unwrap();
    let want = format!("{}.{start}", std::process::id());
    let seen = crate::clean_env::command("bash")
        .args(["-c", "printf %s \"${CDO_SLOT_TEST_KEEPER_OWNER-unset}\""])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&seen.stdout),
        want,
        "the keeper hook a script sees"
    );
    println!("env probe: ran");
}

/// TLS-114: the pre-commit hook sees a staged Rust file whose name git would
/// quote (`src/é` + LF + `x.rs`): it runs fmt (`ci-steps fmt`) and the goldens
/// (`check-goldens --verify-coverage`, then `check-goldens`), stubbed here.
///
/// DISCRIMINATION (2026-11-23): the hook's old `git diff --cached --name-only
/// | grep -qE` (no `-z`) at the fmt test fails (no `ci-steps fmt`: the quoted
/// name does not match `\.rs$`); at the golden test, fails (no
/// `check-goldens`: it does not match `^src/`); restored, passes.
#[cfg(unix)]
#[test]
fn pre_commit_runs_fmt_and_goldens_for_a_quoted_name() {
    pre_commit_runs_fmt_and_goldens("repo", |repo| {
        std::fs::write(repo.join("src/é\nx.rs"), "fn a() {}\n").unwrap();
        crate::git::run(repo, &["add", "src"]);
    });
}

/// TLS-114 (sol r1): an unchanged `src/old.rs` moved to `notes/old.txt`
/// still runs fmt and the goldens: the hook lists the staged names with
/// `--no-renames`, so the deleted Rust source is seen, not only the new name.
///
/// DISCRIMINATION (2026-11-25): `--no-renames` dropped from the hook's
/// `staged_names` fails (no call at all: only `notes/old.txt` is listed);
/// restored, passes.
#[cfg(unix)]
#[test]
fn pre_commit_sees_a_rust_file_renamed_away() {
    pre_commit_runs_fmt_and_goldens("repo", |repo| {
        std::fs::write(repo.join("src/old.rs"), "fn a() {}\n").unwrap();
        crate::git::run(repo, &["add", "src"]);
        crate::git::run(repo, &["commit", "-q", "-m", "base"]);
        std::fs::create_dir_all(repo.join("notes")).unwrap();
        crate::git::run(repo, &["mv", "src/old.rs", "notes/old.txt"]);
    });
}

/// TLS-114 (sol r1, r2): a checkout whose name ends in LF (`repo` + LF) still
/// finds its own `scripts/`: the hook reads the top level exactly, where `$(...)`
/// strips every trailing LF, and so does the REAL `check-goldens
/// --verify-coverage` (only `cargo`, `ci-steps` and `require-rttime` are
/// stubbed; the golden folders are made from this checkout's names).
///
/// DISCRIMINATION (2026-11-25): the hook back on a bare
/// `repo_root="$(git rev-parse --show-toplevel)"` fails (exit 1, "ci-steps not
/// found" under `.../repo`); `check-goldens` back on
/// `repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"` fails (exit
/// 1, "golden COVERAGE check failed"); restored, passes.
#[cfg(unix)]
#[test]
fn pre_commit_reads_a_top_level_ending_in_lf() {
    run_pre_commit("repo\n", true, |repo| {
        std::fs::write(repo.join("src/a.rs"), "fn a() {}\n").unwrap();
        crate::git::run(repo, &["add", "src"]);
    });
}

/// Makes this checkout's golden folders (empty) under `root/tests`, so
/// `check-goldens --verify-coverage` run there passes.
#[cfg(unix)]
pub(crate) fn make_golden_dirs(root: &std::path::Path) {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for e in std::fs::read_dir(manifest.join("tests")).unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        if name.contains("goldens") || name.ends_with("-vectors") || name == "l4-summary-baseline" {
            std::fs::create_dir_all(root.join("tests").join(name)).unwrap();
        }
    }
}

/// TLS-114 (sol r3): `scripts/check-goldens --verify-coverage` run by a
/// relative path checks its OWN checkout even when an exported `CDPATH` names
/// a second checkout holding a passing golden layout (a bare `cd scripts/..`
/// searches `CDPATH` first). This checkout has no golden folders, so the
/// check must fail.
///
/// DISCRIMINATION (2026-11-26): `check-goldens` back on a bare
/// `cd "${self%/*}/.."` fails (exit 0: the other checkout's layout passed);
/// restored, passes.
#[cfg(unix)]
#[test]
fn check_goldens_coverage_ignores_cdpath() {
    let dir = tempfile::tempdir().unwrap();
    let (mine, other) = (dir.path().join("mine"), dir.path().join("other"));
    for root in [&mine, &other] {
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/check-goldens"),
            root.join("scripts/check-goldens"),
        )
        .unwrap();
    }
    make_golden_dirs(&other);
    let out = crate::clean_env::command("bash")
        .args(["scripts/check-goldens", "--verify-coverage"])
        .current_dir(&mine)
        .env("CDPATH", &other)
        .output()
        .expect("spawn check-goldens");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("declared golden directories that no longer exist"),
        "{text}"
    );
}

/// [`run_pre_commit`] with `scripts/check-goldens` stubbed.
#[cfg(unix)]
fn pre_commit_runs_fmt_and_goldens(repo_name: &str, stage: impl FnOnce(&std::path::Path)) {
    run_pre_commit(repo_name, false, stage);
}

/// Runs the pre-commit hook in a new repository `<tmp>/<repo_name>` after
/// `stage`, with `scripts/ci-steps` stubbed, and asserts it passed after
/// running fmt and both golden steps. `real_check_goldens`: this checkout's
/// `scripts/check-goldens` runs, with `cargo` and `require-rttime` stubbed and
/// this checkout's golden folders made (empty) so its coverage check holds.
#[cfg(unix)]
fn run_pre_commit(repo_name: &str, real_check_goldens: bool, stage: impl FnOnce(&std::path::Path)) {
    use std::os::unix::fs::PermissionsExt;
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join(repo_name);
    let bin = dir.path().join("bin");
    let calls = dir.path().join("calls");
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let stub = |p: std::path::PathBuf, name: &str| {
        std::fs::write(
            &p,
            format!("#!/bin/sh\necho \"{name} $*\" >> '{}'\n", calls.display()),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    stub(repo.join("scripts/ci-steps"), "ci-steps");
    if real_check_goldens {
        std::fs::copy(
            manifest.join("scripts/check-goldens"),
            repo.join("scripts/check-goldens"),
        )
        .unwrap();
        stub(repo.join("scripts/require-rttime"), "require-rttime");
        // ⟨TLS-135⟩ check-goldens' entry check (scripts/build-entry) and
        // what it runs, against a private slot folder (CDO_SLOT_DIR below).
        // ⟨TLS-349⟩ With cdo-slot, its whole compared set.
        for f in ["build-entry".to_string()]
            .into_iter()
            .chain(crate::cdo_slot::slot_files())
        {
            std::fs::copy(
                manifest.join("scripts").join(&f),
                repo.join("scripts").join(&f),
            )
            .unwrap();
        }
        stub(bin.join("cargo"), "cargo");
        make_golden_dirs(&repo);
    } else {
        stub(repo.join("scripts/check-goldens"), "check-goldens");
    }
    crate::git::run(&repo, &["init", "-q"]);
    stage(&repo);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .arg(manifest.join("scripts/git-hooks/pre-commit"))
        .current_dir(&repo)
        .env("HOME", dir.path())
        .env("PATH", path)
        .env("CHECK_GOLDENS_FORCE", "1")
        .env("CDO_SLOT_DIR", dir.path().join("slot"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("spawn the pre-commit hook");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    let got = std::fs::read_to_string(&calls).unwrap_or_default();
    if real_check_goldens {
        assert!(text.contains("check-goldens: coverage OK"), "{text}");
        assert!(
            got.starts_with(
                "ci-steps fmt\ncargo nextest --version\nrequire-rttime \n\
                 cargo nextest run --profile goldens --test r4"
            ),
            "{got}\n{text}"
        );
    } else {
        assert_eq!(
            got, "ci-steps fmt\ncheck-goldens --verify-coverage\ncheck-goldens \n",
            "{text}"
        );
    }
}

/// TLS-236: `task-affected`'s path map skips only prose no test reads (`docs/`,
/// the top-level `*.md` files). A `*.md` a test reads byte for byte (the
/// `tests/gate-goldens/` goldens) selects tests like any other path.
/// Proof (2026-12-05): the old arm `docs/*|*.md) ;;` restored -> the golden row
/// printed "" (red); reverted -> green. The bench arm back to `benches/*) ;;` -> the
/// bench row printed "" (red); reverted -> green.
#[test]
fn task_affected_maps_a_markdown_golden_to_tests() {
    let filter = |paths: &str| {
        let mut child = crate::clean_env::command("bash")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/ci-steps"))
            .arg("affected-filter")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn bash scripts/ci-steps affected-filter");
        use std::io::Write as _;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(paths.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    // Prose no test reads: nothing runs.
    assert_eq!(
        filter("docs/superpowers/notes/n.md\nCHANGELOG.md\nCLAUDE.md\n"),
        ""
    );
    // A golden a test reads, in an unmapped folder: the whole suite.
    assert_eq!(filter("tests/gate-goldens/x.md\n"), "ALL");
    // In a mapped umbrella: that umbrella, like its .rs files.
    assert_eq!(filter("tests/cli/x.md\n"), "binary(cli)");
    assert_eq!(filter("tests/cli/x.rs\n"), "binary(cli)");
    // A bench source: sleep_log_isolation (in cli) scans every one.
    assert_eq!(filter("benches/lsp_pipeline.rs\n"), "binary(cli)");
}

/// ⟨TLS-199⟩ The rewrite switches the tests below set: the one the goldens read,
/// and a made-up `REMINT_` one (the prefix is the rule, not a list). Split so
/// `regen_atomic_writes`' scanners do not take these tests for regen paths.
#[cfg(unix)]
const T199_SWITCHES: [&str; 2] = [
    concat!("REGEN_", "TEMP_GOLDENS"),
    concat!("REM", "INT_T199"),
];

/// A stub `cargo` in `bin`: it appends `<args> |<each REGEN_/REMINT_ variable it
/// sees, sorted>` to `log` and prints a passing libtest line. ⟨TLS-308⟩ Each path in
/// `T199_PLANT` that still exists when it runs is logged to `<log>.planted` (a build
/// on a folder no check reset first); `--version` and `fmt`, which build nothing,
/// are not checked.
#[cfg(unix)]
fn t199_switch_logging_cargo(bin: &std::path::Path, log: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(bin).unwrap();
    std::fs::write(
        bin.join("cargo"),
        format!(
            r#"#!/bin/sh
echo "$* |$(env | grep -E '^(REGEN|REMINT)_' | sort | tr '\n' ' ')" >> '{log}'
case " $* " in *' --version '* | ' fmt '*) ;; *)
  for f in $T199_PLANT; do [ -e "$f" ] && echo "$* <- $f" >> '{log}.planted'; done ;; esac
[ -n "$KILL_HOLDER" ] && bash "$KILL_HOLDER" "$CARGO_TARGET_DIR"
echo 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'
"#,
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("cargo"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// ⟨TLS-308⟩ An empty rlib planted in each of `profiles` (under `target`); their
/// paths, as `T199_PLANT` takes them.
#[cfg(unix)]
fn t199_plant(target: &std::path::Path, profiles: &[&str]) -> String {
    let mut paths = Vec::new();
    for p in profiles {
        let f = target.join(p).join("deps/libz-planted.rlib");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, b"").unwrap();
        paths.push(f.display().to_string());
    }
    paths.join(" ")
}

/// ⟨TLS-308⟩ No cargo call ran while a planted rlib was there, and none is left.
#[cfg(unix)]
fn t199_healed(what: &str, plant: &str, log: &std::path::Path, text: &str) {
    let mut seen = log.as_os_str().to_owned();
    seen.push(".planted");
    let seen = std::fs::read_to_string(&seen).unwrap_or_default();
    assert_eq!(seen, "", "{what}: cargo ran on an unchecked folder: {text}");
    for f in plant.split(' ') {
        assert!(
            !std::path::Path::new(f).exists(),
            "{what}: {f} left: {text}"
        );
    }
}

/// The run's exit code and its stdout and stderr, joined.
#[cfg(unix)]
fn t199_output(cmd: &mut std::process::Command) -> (Option<i32>, String) {
    let out = cmd.output().expect("spawn the gate script");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code(), text)
}

/// The script said it ignored each switch, and every cargo call in `log` saw
/// none; the calls, for the caller's own checks.
#[cfg(unix)]
fn t199_cleared(script: &str, text: &str, log: &std::path::Path) -> Vec<String> {
    for s in T199_SWITCHES {
        let line =
            format!("{script}: ignoring {s} (a verification run never rewrites expected results)");
        assert!(text.contains(&line), "{text}");
    }
    let calls: Vec<String> = std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    assert!(!calls.is_empty(), "the stub cargo ran: {text}");
    for c in &calls {
        assert!(
            c.ends_with(" |"),
            "a cargo call saw a rewrite switch: {c}\n{text}"
        );
    }
    calls
}

/// TLS-199 (T1): `ci-steps` runs no test under a rewrite switch. With
/// `REGEN_TEMP_GOLDENS` and a `REMINT_` switch exported, its `test` step (the
/// task gate's whole suite and doc tests) and `task-affected-tests` (the inner
/// loop) hand cargo neither, and say so. A scratch copy of `scripts/`, `cargo`
/// and the helper scripts stubbed.
///
/// Break proof (B1): `clear_rewrite_switches`' pattern without `REMINT_*` ->
/// red (the `REMINT_` switch reaches cargo, no line for it).
#[cfg(unix)]
#[test]
fn ci_steps_runs_no_test_under_a_rewrite_switch() {
    let s = T199CiSteps::new();
    for step in ["test", "task-affected-tests"] {
        let (code, text) = s.run(step);
        assert_eq!(code, Some(0), "{step}: {text}");
        let calls = t199_cleared("ci-steps", &text, &s.log);
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("nextest run --workspace")),
            "{step}: {calls:?}"
        );
    }
}

/// ⟨TLS-411⟩ A red test run says how many tests failed, and stays red: the `test`
/// step, the inner loop's whole-suite run and its filtered run. After a build
/// error (cargo's 101) the JUnit report is an older run's, so no count is said.
/// (The limit of 20 itself: `nextest_groups::a_suite_run_goes_on_to_20_failures`.)
#[cfg(unix)]
#[test]
fn ci_steps_counts_the_failed_tests() {
    let s = T199CiSteps::new();
    let cargo = s.dir.path().join("bin/cargo");
    let body = std::fs::read_to_string(&cargo).unwrap();
    let stub = r#"case "$*" in *--no-run*) ;; "nextest run "*)
  [ -z "${NX_NO_REPORT:-}" ] || exit "$NX_RC"
  mkdir -p "$CARGO_TARGET_DIR/nextest/default"
  echo '<testsuites name="nextest-run" tests="9" skipped="0" failures="2" errors="1" uuid="u" time="1">' > "$CARGO_TARGET_DIR/nextest/default/junit.xml"
  echo '    <testsuite name="x" tests="9" skipped="0" errors="7" failures="7">' >> "$CARGO_TARGET_DIR/nextest/default/junit.xml"
  exit "$NX_RC" ;; esac
"#;
    std::fs::write(&cargo, body + stub).unwrap();
    let count = "ci-steps: 3 test(s) failed";
    let red = |step: &str, call: &str| {
        for (rc, said) in [("100", true), ("101", false)] {
            let (code, text) = s.run_env(step, &s.repo, &[("NX_RC", rc)]);
            // `test` fails with 1; the inner loop passes nextest's own code on.
            let want = if step == "test" { "1" } else { rc };
            assert_eq!(code, want.parse().ok(), "{step} {rc}: {text}");
            assert_eq!(text.contains(count), said, "{step} {rc}: {text}");
            let log = std::fs::read_to_string(&s.log).unwrap();
            assert!(
                log.lines()
                    .any(|l| l.starts_with(call) && !l.contains("--no-run")),
                "{step}: {log}"
            );
        }
    };
    red("test", "nextest run --workspace");
    // A run that wrote no report: never the last run's count.
    let (code, text) = s.run_env("test", &s.repo, &[("NX_RC", "100"), ("NX_NO_REPORT", "1")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(!text.contains("test(s) failed"), "{text}");
    red("task-affected-tests", "nextest run --workspace");
    // A committed tree and one changed bench: the filtered run.
    crate::git::run(&s.repo, &["add", "-A"]);
    crate::git::run(
        &s.repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    std::fs::create_dir(s.repo.join("benches")).unwrap();
    std::fs::write(s.repo.join("benches/b.rs"), "").unwrap();
    red(
        "task-affected-tests",
        "nextest run -p al-sem --lib --test cli -E",
    );
}

/// A scratch copy of `scripts/` in a git repo, with a stub `cargo` that logs
/// the switches it sees, stub `tree-stamp`, `require-rttime` and
/// `nextest-priority-check`, a fake grammar and no CDO slot.
#[cfg(unix)]
struct T199CiSteps {
    dir: tempfile::TempDir,
    repo: std::path::PathBuf,
    log: std::path::PathBuf,
}

#[cfg(unix)]
impl T199CiSteps {
    fn new() -> T199CiSteps {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        crate::copy_dir(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")),
            &repo.join("scripts"),
        );
        for s in ["tree-stamp", "require-rttime", "nextest-priority-check"] {
            std::fs::write(repo.join("scripts").join(s), "#!/bin/sh\necho stub\n").unwrap();
        }
        let grammar = dir.path().join("grammar/src");
        std::fs::create_dir_all(&grammar).unwrap();
        std::fs::write(grammar.join("node-types.json"), "[]").unwrap();
        let log = dir.path().join("cargo.log");
        t199_switch_logging_cargo(&dir.path().join("bin"), &log);
        crate::git::run(&repo, &["init", "-q"]);
        std::fs::create_dir(dir.path().join("tmp")).unwrap();
        T199CiSteps { dir, repo, log }
    }

    /// `ci-steps <step>` with both switches exported; the log starts empty.
    fn run(&self, step: &str) -> (Option<i32>, String) {
        self.run_from(step, &self.repo)
    }

    /// The same, run from `cwd` (bash's `$PWD` spelled as given, so a symlink
    /// stays a symlink), with `CARGO_HOME` the scratch folder's `cargo-home`.
    fn run_from(&self, step: &str, cwd: &std::path::Path) -> (Option<i32>, String) {
        self.run_env(step, cwd, &[])
    }

    /// [`T199CiSteps::run_from`] with `env` on top.
    fn run_env(
        &self,
        step: &str,
        cwd: &std::path::Path,
        env: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let _ = std::fs::remove_file(&self.log);
        let d = self.dir.path();
        let path = format!(
            "{}:{}",
            d.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let mut cmd = crate::clean_env::command("bash");
        crate::cdo_slot::owned(&mut cmd)
            .arg(self.repo.join("scripts/ci-steps"))
            .arg(step)
            .current_dir(cwd)
            .env("PWD", cwd)
            .env("CARGO_HOME", d.join("cargo-home"))
            .env("PATH", path)
            .env("TREE_SITTER_AL_PATH", d.join("grammar"))
            .env("CARGO_TARGET_DIR", d.join("target"))
            // ⟨TLS-316⟩ perf-bounds sweeps and fills it: never the host's.
            .env("TMPDIR", d.join("tmp"))
            // No slot here: build_entry checks nothing.
            .env("CDO_SLOT_DIR", "/proc/no-slot-here");
        for s in T199_SWITCHES {
            cmd.env(s, "1");
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        // ⟨TLS-322⟩ On x86-64: `all` and perf-bounds are refused elsewhere.
        t199_output(crate::on_host(&mut cmd, "x86_64"))
    }
}

/// ⟨TLS-308⟩ Use pins: every building step of `ci-steps` checks its profile
/// folders before its cargo. Per step, an empty rlib is planted in each profile it
/// builds in (`test` and the debug steps: debug; `clippy`, `clippy-shipped`:
/// release; `clippy-windows`: the Windows triple's release and the host's); no
/// cargo call sees it and none is left.
///
/// Proofs (with Edit, reverted; proofs.md): `heal_target "ci-steps test"` (:531)
/// removed -> red at `test`; the per-step case's debug, release and Windows lines
/// each removed -> red at their steps.
#[cfg(unix)]
#[test]
fn ci_steps_checks_its_build_folders_before_each_build() {
    let s = T199CiSteps::new();
    let target = s.dir.path().join("target");
    let win = "x86_64-pc-windows-gnu/release";
    for (step, profiles) in [
        ("test", &["debug"][..]),
        ("task-affected-tests", &["debug"][..]),
        ("clippy-dev", &["debug"][..]),
        ("clippy-dev-all", &["debug"][..]),
        ("gen-syntax", &["debug"][..]),
        ("clippy", &["release"][..]),
        ("clippy-shipped", &["release"][..]),
        ("clippy-windows", &[win, "release"][..]),
    ] {
        let plant = t199_plant(&target, profiles);
        let (_, text) = s.run_env(step, &s.repo, &[("T199_PLANT", plant.as_str())]);
        t199_healed(step, &plant, &s.log, &text);
    }
}

/// ⟨TLS-316⟩ With no `python3` on PATH the build folders cannot be checked: a building
/// step refuses (exit 1) and runs no cargo. PATH: the stub cargo, then links to every
/// program on this process's PATH but `python3`.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn ci_steps_refuses_without_python3() {
    let s = T199CiSteps::new();
    let farm = s.dir.path().join("farm");
    link_farm(&farm, "python3");
    assert!(!farm.join("python3").exists() && farm.join("flock").exists());
    let path = format!("{}:{}", s.dir.path().join("bin").display(), farm.display());
    let (code, text) = s.run_env("clippy-dev", &s.repo, &[("PATH", &path)]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("no python3, so the build folders cannot be checked"),
        "{text}"
    );
    let calls = std::fs::read_to_string(&s.log).unwrap_or_default();
    assert_eq!(calls, "", "cargo ran on unchecked folders: {text}");
}

/// ⟨TLS-308 fix check⟩ perf-bounds: a holder that dies during the build is
/// reported (exit 2), not hidden by the release after it.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md (F3).
#[cfg(unix)]
#[test]
fn perf_bounds_stops_when_its_holder_dies() {
    let s = T199CiSteps::new();
    let (code, text) = s.run_env(
        "perf-bounds",
        &s.repo,
        &[("KILL_HOLDER", crate::KILL_HOLDER)],
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("the folders were not held"), "{text}");
}

/// TLS-199 (T5): a gate REFUSES when a file would hand the tests a switch after
/// its own clear. `ci-steps test` exits 1 with a line naming the file and the
/// reason, and no cargo call runs, for each case: a `.cargo/config.toml` `[env]`
/// entry (cargo sets it for every test) and a `.config/nextest.toml` naming one
/// (review r1, sol); any `REGEN_` key (`REGEN_X`); a config in the folder above
/// the repo; one in `$CARGO_HOME`; one reached only by the physical path (run
/// through a symlink); an `include` key; a nextest setup script; a TOML escape
/// that spells a switch (review r2); an `[[include]]` table; a `runner` key
/// (review r3). A Windows path with escaped backslashes passes.
///
/// Break proofs: B7, the `[ "$bad" = 0 ] || return 1` line of
/// `clear_rewrite_switches` removed -> red (exit 0, cargo ran); R1-R7, R4b
/// (one check of the walk or the file removed each) -> red at its case.
#[cfg(unix)]
#[test]
fn ci_steps_refuses_a_config_that_sets_a_rewrite_switch() {
    let s = T199CiSteps::new();
    let d = s.dir.path();
    // The repo again through a symlink in another folder: its logical ancestors
    // do not hold `d`, its physical ones do.
    let link_dir = tempfile::tempdir().unwrap();
    let link = link_dir.path().join("repo");
    std::os::unix::fs::symlink(&s.repo, &link).unwrap();
    let above = format!(
        "{}/.cargo/config.toml",
        d.file_name().unwrap().to_string_lossy()
    );
    let set = |k: &str| format!("[env]\n{k} = \"1\"\n");
    let switch = T199_SWITCHES[0];
    // (case, file, its text, the run's folder, what the refusal line holds)
    let cases = [
        (
            "cargo [env]",
            s.repo.join(".cargo/config.toml"),
            set(switch),
            &s.repo,
            "/repo/.cargo/config.toml names a rewrite switch".to_string(),
        ),
        (
            "nextest",
            s.repo.join(".config/nextest.toml"),
            set(switch),
            &s.repo,
            "/repo/.config/nextest.toml names a rewrite switch".to_string(),
        ),
        (
            "any REGEN_ key",
            s.repo.join(".cargo/config.toml"),
            set("REGEN_X"),
            &s.repo,
            "/repo/.cargo/config.toml names a rewrite switch".to_string(),
        ),
        (
            "the folder above the repo",
            d.join(".cargo/config.toml"),
            set(switch),
            &s.repo,
            format!("/{above} names a rewrite switch"),
        ),
        (
            "CARGO_HOME",
            d.join("cargo-home/config.toml"),
            set(switch),
            &s.repo,
            "/cargo-home/config.toml names a rewrite switch".to_string(),
        ),
        (
            "a physical ancestor only",
            d.join(".cargo/config.toml"),
            set(switch),
            &link,
            format!("/{above} names a rewrite switch"),
        ),
        (
            "an include",
            s.repo.join(".cargo/config.toml"),
            "include = \"more.toml\"\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has an include key".to_string(),
        ),
        (
            "an include table",
            s.repo.join(".cargo/config.toml"),
            "[[include]]\npath = \"more.toml\"\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has an include table".to_string(),
        ),
        (
            "a runner",
            s.repo.join(".cargo/config.toml"),
            "[target.x86_64-unknown-linux-gnu]\nrunner = \"./run.sh\"\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a runner key".to_string(),
        ),
        (
            "a runner in an inline table",
            s.repo.join(".cargo/config.toml"),
            "[target]\nx86_64-unknown-linux-gnu = { runner = \"./r.sh\" }\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a runner key".to_string(),
        ),
        (
            "a nextest setup script",
            s.repo.join(".config/nextest.toml"),
            "[scripts.setup.x]\ncommand = \"true\"\n".to_string(),
            &s.repo,
            "/repo/.config/nextest.toml has a setup script".to_string(),
        ),
        (
            "an escape",
            s.repo.join(".cargo/config.toml"),
            "[env]\n\"RE\\u0047EN_X\" = \"1\"\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a TOML escape".to_string(),
        ),
        (
            "an escape in a multi-line basic string",
            s.repo.join(".cargo/config.toml"),
            "[env]\nP = \"\"\"\\u0047\"\"\"\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a TOML escape".to_string(),
        ),
        (
            "an escape after an apostrophe in a basic string",
            s.repo.join(".cargo/config.toml"),
            "[env]\nP = \"it's \\u0047\"\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a TOML escape".to_string(),
        ),
        (
            "an escape after a multi-line basic string closed by four quotes",
            s.repo.join(".cargo/config.toml"),
            "a = [\"\"\"a\"\"\"\", \"\\u0047\"]\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a TOML escape".to_string(),
        ),
        (
            "an escape after a multi-line literal string closed by four quotes",
            s.repo.join(".cargo/config.toml"),
            "a = ['''a'''', \"\\u0047\"]\n".to_string(),
            &s.repo,
            "/repo/.cargo/config.toml has a TOML escape".to_string(),
        ),
    ];
    for (case, file, text, cwd, shown) in &cases {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        let (code, out) = s.run_from("test", cwd);
        assert_eq!(code, Some(1), "{case}: {out}");
        assert!(
            out.lines()
                .any(|l| l.starts_with("ci-steps: refusing: ") && l.contains(shown.as_str())),
            "{case}: no line holds {shown:?}: {out}"
        );
        assert!(!s.log.exists(), "{case}: cargo ran: {out}");
        std::fs::remove_file(file).unwrap();
    }
    // With none of the files the same repo passes (the precondition of every red).
    assert_eq!(s.run("test").0, Some(0));
    // No escape that spells a letter: literal strings have no escapes (a
    // Windows path), an escaped backslash is not one, nor is a comment (one
    // with a quote, so the comment state matters), nor one after a string
    // closed by four quotes.
    let file = s.repo.join(".cargo/config.toml");
    for text in [
        "[env]\nP = 'C:\\Users\\me'\n",
        "[env]\nP = '''C:\\x\\u'''\n",
        "[env]\nP = \"C:\\\\Users\\\\x\"\n",
        "# a \"quoted \\u0047 comment\n",
        "a = \"\"\"a\"\"\"\" # \\u0047\n",
    ] {
        std::fs::write(&file, text).unwrap();
        let (code, out) = s.run("test");
        assert_eq!(code, Some(0), "{text:?}: {out}");
    }
    // A scan that cannot run (here an `awk` that fails) refuses: fail closed.
    {
        use std::os::unix::fs::PermissionsExt;
        let awk = s.dir.path().join("bin/awk");
        std::fs::write(&awk, "#!/bin/sh\nexit 2\n").unwrap();
        std::fs::set_permissions(&awk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(&file, "[env]\nP = \"1\"\n").unwrap();
        let (code, out) = s.run("test");
        std::fs::remove_file(&awk).unwrap();
        assert_eq!(code, Some(1), "a failing awk: {out}");
        assert!(
            out.lines().any(|l| l.starts_with("ci-steps: refusing: ")
                && l.contains("/repo/.cargo/config.toml could not scan for TOML escapes")),
            "a failing awk: {out}"
        );
        assert!(!s.log.exists(), "a failing awk: cargo ran: {out}");
    }
}

/// TLS-199 (T6): `scripts/disc-proof.py` runs its `cargo test` with no rewrite
/// switch (review r1, sol: a proof could re-mint a file and still say GOOD),
/// and says so. A scratch copy of the script and build-entry, a stub `cargo`
/// that fails while the spec's file is broken.
///
/// Break proof (B8): `env=TEST_ENV` dropped from `run_test`'s `subprocess.run`
/// -> red (both cargo calls see both switches).
#[cfg(unix)]
#[test]
fn disc_proof_runs_no_test_under_a_rewrite_switch() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::create_dir_all(d.join("scripts")).unwrap();
    for f in ["disc-proof.py", "build-entry"] {
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("scripts")
                .join(f),
            d.join("scripts").join(f),
        )
        .unwrap();
    }
    let code_file = d.join("code.txt");
    std::fs::write(&code_file, "good\n").unwrap();
    let log = d.join("cargo.log");
    t199_switch_logging_cargo(&d.join("bin"), &log);
    // The stub fails while the file is broken, so the proof is GOOD.
    let cargo = d.join("bin/cargo");
    let stub = std::fs::read_to_string(&cargo).unwrap();
    std::fs::write(
        &cargo,
        stub.replacen(
            "echo 'test result",
            &format!(
                "grep -q broken '{}' && exit 1\necho 'test result",
                code_file.display()
            ),
            1,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spec = d.join("spec.json");
    std::fs::write(
        &spec,
        serde_json::json!([{
            "label": "t199", "file": code_file, "test": "t", "old": "good", "new": "broken"
        }])
        .to_string(),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        d.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let mut cmd = crate::clean_env::command("python3");
    cmd.arg(d.join("scripts/disc-proof.py"))
        .arg(&spec)
        .current_dir(d)
        .env("PATH", path);
    for s in T199_SWITCHES {
        cmd.env(s, "1");
    }
    let (code, text) = t199_output(&mut cmd);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("ALL PROOFS GOOD"), "{text}");
    let calls = t199_cleared("disc-proof", &text, &log);
    assert_eq!(calls.len(), 2, "the broken and the restored run: {calls:?}");
}

/// TLS-199 (T2): `check-goldens`' verify run sees no rewrite switch, and says
/// so; with `--regen`, its regen run sees exactly `REGEN_TEMP_GOLDENS=1` (no
/// leftover `REMINT_*`: review r1, Fable), and the verify run after it none. A
/// scratch copy of `scripts/`, `cargo` and `require-rttime` stubbed.
///
/// Every cargo call is checked, the `cargo nextest --version` probe too (a real
/// run caught it ahead of the clear). Break proof (B2): the
/// `clear_rewrite_switches check-goldens || exit 1` call removed -> red (every
/// cargo call sees both switches; with `--regen` the regen run sees
/// `REMINT_T199` too).
#[cfg(unix)]
#[test]
fn check_goldens_verifies_under_no_rewrite_switch() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, bin) = (dir.path().join("repo"), dir.path().join("bin"));
    crate::copy_dir(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")),
        &repo.join("scripts"),
    );
    std::fs::write(repo.join("scripts/require-rttime"), "#!/bin/sh\nexit 0\n").unwrap();
    let log = dir.path().join("cargo.log");
    t199_switch_logging_cargo(&bin, &log);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    // ⟨TLS-308⟩ Use pins: an empty rlib planted in the debug profile before each
    // run is reset before any cargo call (the plain run: check-goldens' second
    // heal_target; --regen: its first, before the regen run). Proofs (Edit,
    // reverted; proofs.md): either call removed -> red (`<log>.planted` names it).
    let run = |args: &[&str]| {
        let _ = std::fs::remove_file(&log);
        let plant = t199_plant(&dir.path().join("target"), &["debug"]);
        let mut cmd = crate::clean_env::command("bash");
        crate::cdo_slot::owned(&mut cmd)
            .arg(repo.join("scripts/check-goldens"))
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            // ⟨TLS-308⟩ No git repo here, so name the target (no cargo metadata).
            .env("CARGO_TARGET_DIR", dir.path().join("target"))
            .env("T199_PLANT", &plant)
            .env("CHECK_GOLDENS_FORCE", "1")
            .env("CDO_SLOT_DIR", "/proc/no-slot-here");
        for s in T199_SWITCHES {
            cmd.env(s, "1");
        }
        let (code, text) = t199_output(&mut cmd);
        assert_eq!(code, Some(0), "{args:?}: {text}");
        t199_healed(&format!("{args:?}"), &plant, &log, &text);
        text
    };
    let text = run(&[]);
    let calls = t199_cleared("check-goldens", &text, &log);
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.starts_with("nextest run --profile goldens"))
            .count(),
        1,
        "{calls:?}"
    );

    // --regen: the regen run with the switches, then the verify run without.
    let text = run(&["--regen"]);
    let all: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|c| c.starts_with("nextest run --profile goldens"))
        .map(str::to_string)
        .collect();
    assert_eq!(all.len(), 2, "{all:?}\n{text}");
    assert!(
        all[0].ends_with(&format!(" |{}=1 ", T199_SWITCHES[0])),
        // Not spelled out: a fn whose text names the switch counts as a regen
        // path for `regen_paths_write_only_through_write_golden`.
        "the regen run must see {}=1 and nothing else: {all:?}",
        T199_SWITCHES[0]
    );
    assert!(
        all[1].ends_with(" |"),
        "the verify run saw a switch: {all:?}"
    );
    for s in T199_SWITCHES {
        assert!(
            text.contains(&format!("check-goldens: ignoring {s} ")),
            "{text}"
        );
    }
}

/// TLS-199 (T3): `cdo-gate --only harness` (a pre-submit subset; the full gate
/// clears at the same place) runs its build and its phase under no rewrite
/// switch, and says so. A committed scratch copy of `scripts/` (so the gate's
/// git and file checks never touch the real checkout; review r1, Fable), a stub
/// `cargo`, a slot of its own.
///
/// Break proof (B3): the `clear_rewrite_switches cdo-gate || exit 1` call
/// removed -> red (the phase's cargo sees both switches).
#[cfg(unix)]
#[test]
fn cdo_gate_runs_no_phase_under_a_rewrite_switch() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, bin, target, ws) = (
        dir.path().join("repo"),
        dir.path().join("bin"),
        dir.path().join("target"),
        dir.path().join("ws"),
    );
    crate::copy_dir(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")),
        &repo.join("scripts"),
    );
    crate::git::run(&repo, &["init", "-q", "-b", "master"]);
    crate::git::run(&repo, &["add", "scripts"]);
    crate::git::run(&repo, &["commit", "-q", "-m", "scripts"]);
    std::fs::create_dir_all(&ws).unwrap();
    let log = dir.path().join("cargo.log");
    t199_switch_logging_cargo(&bin, &log);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    // ⟨TLS-308⟩ A use pin: an empty rlib planted in the cdo profile is reset before
    // the gate's first cargo call. Proof (Edit, reverted; proofs.md): cdo-gate's
    // `heal_target cdo-gate cdo` removed -> red.
    let plant = t199_plant(&target, &["cdo"]);
    let mut cmd = crate::clean_env::command("bash");
    crate::cdo_slot::owned(&mut cmd)
        .arg(repo.join("scripts/cdo-gate"))
        .args(["--only", "harness"])
        .arg(&ws)
        .current_dir(&repo)
        .env("PATH", path)
        .env("HOME", dir.path())
        .env("T199_PLANT", &plant)
        .env("CARGO_TARGET_DIR", &target)
        .env("CDO_SLOT_DIR", target.join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        .env("CDO_PRESUBMIT_DIR", target.join("presubmit"));
    for s in T199_SWITCHES {
        cmd.env(s, "1");
    }
    let (code, text) = t199_output(&mut cmd);
    assert_eq!(code, Some(0), "{text}");
    let calls = t199_cleared("cdo-gate", &text, &log);
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("test --profile cdo --test program_resolve_harness ")),
        "the phase ran: {calls:?}"
    );
    t199_healed("cdo-gate", &plant, &log, &text);
}

/// ⟨TLS-294⟩ `check-parse-path-locale` allows libgcc's outlined atomics
/// (`__aarch64_ldadd4_acq_rel`, ...) by exact name, and only when the checked
/// objects' own ELF headers say AArch64 (review r1: not the host's or gcc's name).
/// A made-up `__aarch64_foo`, a family name with a suffix added and `towlower` are
/// refused in AArch64 objects; a family name is refused in x86_64 objects while the
/// host says aarch64 (a stub `gcc -dumpmachine` and `uname` on PATH), in a mix of
/// AArch64 and x86_64 objects, beside an object with no ELF header, and (r2) beside
/// an AArch64 object whose header is cut short (the whole header is needed). The call
/// graph and the objects' headers are hand-written (`--check-ci <x.ci>`, read with
/// `<x>.o`), so no arm64 build is needed.
///
/// Proofs (with Edit, reverted): /work/.al-sem/tools-notes/tls294/proofs.md.
#[cfg(unix)]
#[test]
fn locale_check_allows_outlined_atomics_on_aarch64_only() {
    use std::os::unix::fs::PermissionsExt;
    const AARCH64: Option<u16> = Some(183);
    const X86_64: Option<u16> = Some(62);
    // ⟨r2⟩ An AArch64 header cut to its first 20 bytes (e_machine readable, the rest gone).
    const AARCH64_CUT: Option<u16> = Some(u16::MAX);
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (tool, body) in [
        (
            "gcc",
            r#"[ "$1" = -dumpmachine ] && echo aarch64-linux-gnu; exit 0"#,
        ),
        ("uname", "echo aarch64"),
    ] {
        let p = bin.join(tool);
        std::fs::write(&p, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    // An object file: a 64-bit little-endian ELF header with <machine>, or no ELF at all.
    let object = |machine: Option<u16>| -> Vec<u8> {
        let Some(m) = machine else {
            return b"not an object".to_vec();
        };
        let cut = machine == AARCH64_CUT;
        let m = if cut { 183 } else { m };
        let mut h = vec![0x7f, b'E', b'L', b'F', 2, 1, 1];
        h.resize(16, 0);
        h.extend_from_slice(&1u16.to_le_bytes()); // e_type: ET_REL
        h.extend_from_slice(&m.to_le_bytes()); // e_machine
        h.resize(if cut { 20 } else { 64 }, 0);
        h
    };
    // The first .ci holds the scanner root calling <callee>; one object per entry.
    let check = |objects: &[Option<u16>], callee: &str| {
        let root = "tree_sitter_al_external_scanner_create";
        let mut cis = Vec::new();
        for (i, m) in objects.iter().enumerate() {
            let ci = dir.path().join(format!("o{i}.ci"));
            let body = if i == 0 {
                format!(
                    "node: {{ title: \"{root}\" label: \"r\" }}\n\
                     edge: {{ sourcename: \"{root}\" targetname: \"{callee}\" }}\n"
                )
            } else {
                String::new()
            };
            std::fs::write(&ci, body).unwrap();
            std::fs::write(dir.path().join(format!("o{i}.o")), object(*m)).unwrap();
            cis.push(ci);
        }
        let out = crate::clean_env::command("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/scripts/check-parse-path-locale"
            ))
            .arg("--check-ci")
            .args(&cis)
            .env("PATH", &path)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out.status.code(), text)
    };
    for callee in [
        "__aarch64_ldadd4_acq_rel",
        "__aarch64_cas16_sync",
        "__aarch64_swp1_relax",
    ] {
        let (code, text) = check(&[AARCH64, AARCH64], callee);
        assert_eq!(code, Some(0), "{callee}: {text}");
        assert!(text.starts_with("target aarch64 "), "{text}");
    }
    for (what, objects, callee) in [
        ("made-up", &[AARCH64][..], "__aarch64_foo"),
        ("suffixed", &[AARCH64], "__aarch64_ldadd4_acq_relx"),
        ("towlower", &[AARCH64], "towlower"),
        (
            "x86_64 objects",
            &[X86_64, X86_64],
            "__aarch64_ldadd4_acq_rel",
        ),
        ("mixed", &[AARCH64, X86_64], "__aarch64_ldadd4_acq_rel"),
        ("no ELF", &[AARCH64, None], "__aarch64_ldadd4_acq_rel"),
        (
            "cut header",
            &[AARCH64, AARCH64_CUT, AARCH64],
            "__aarch64_ldadd4_acq_rel",
        ),
    ] {
        let (code, text) = check(objects, callee);
        assert_eq!(code, Some(1), "{what}: {text}");
        assert!(
            text.contains(&format!("NOT ALLOWED {callee}: from")),
            "{what}: {text}"
        );
    }
}

/// ⟨TLS-294 r1⟩ The production wiring: the real check (gcc on the real tree-sitter
/// and grammar sources, as the `locale` step runs it) takes its target from the
/// objects it compiled. On an x86_64 host it names `x86_64` and refuses its own
/// injected `__aarch64_ldadd4_acq_rel` call.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls294/proofs.md.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn locale_check_takes_its_target_from_the_objects_it_compiled() {
    let root = env!("CARGO_MANIFEST_DIR");
    let env = std::env::var("TREE_SITTER_AL_PATH").ok().map(Into::into);
    let (grammar, _) = crate::grammar_cmd::find(std::path::Path::new(root), env).unwrap();
    let out = crate::clean_env::command("python3")
        .arg(format!("{root}/scripts/check-parse-path-locale"))
        .current_dir(root)
        .env("TREE_SITTER_AL_PATH", &grammar)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.lines()
            .any(|l| l == "target x86_64 (the checked objects' ELF headers)"),
        "{text}"
    );
    assert!(
        text.lines().any(|l| l
            == "check-parse-path-locale: an injected __aarch64_ldadd4_acq_rel call in \
                x86_64 objects is refused (as it must be)"),
        "{text}"
    );
}

/// ⟨TLS-449, TLS-528⟩ cdo-gate FAILS, before cargo runs, when a phase that reads the private
/// CDO goldens is to run (every one but lsp and l4) and they are not all there: no store, a
/// blob the manifest names missing, or a blob whose bytes changed (counted, not named); and on
/// the real rule (this tree's manifest, the store at ALSEM_CDO_GOLDENS) too. Breaks: skip the
/// check -> every refusal row fails; only for the output phase -> the harness row.
#[cfg(unix)]
#[test]
fn cdo_gate_fails_without_the_private_cdo_goldens() {
    use std::os::unix::fs::PermissionsExt;
    let stub = tempfile::tempdir().unwrap();
    let calls = stub.path().join("calls");
    std::fs::write(
        stub.path().join("cargo"),
        format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 0\n", calls.display()),
    )
    .unwrap();
    std::fs::set_permissions(
        stub.path().join("cargo"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let ws = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let blob = "a golden\n";
    let hash: String = {
        use sha2::{Digest, Sha256};
        Sha256::digest(blob.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let gate = |only: &str, env: &[(&str, &str)]| {
        let mut base = crate::clean_env::command("bash");
        let cmd = crate::cdo_slot::owned(&mut base);
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-gate"))
            .args(["--only", only])
            .arg(ws.path())
            .env("TREE_SITTER_AL_PATH", NO_HOST_GRAMMAR)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    stub.path().display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("HOME", stub.path())
            .env("CARGO_TARGET_DIR", target.path())
            .env("CDO_SLOT_DIR", target.path().join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_PRESUBMIT_DIR", target.path().join("presubmit"))
            .env("CDO_PASS_DIR", target.path().join("pass"))
            .env("ALSEM_IR_CACHE", "off");
        for (k, v) in env {
            if v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }
        let out = cmd.output().unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let s = store.path().to_str().unwrap();
    let refused = |env: &[(&str, &str)], why: &str| {
        for only in ["output", "harness", "lib", "impact"] {
            let (code, text) = gate(only, env);
            assert_eq!(code, Some(1), "{only}, {why}: {text}");
            assert!(
                text.contains("cdo-gate: FAILED: the private CDO goldens: ") && text.contains(why),
                "{only}, {why}: {text}"
            );
            assert!(!text.contains("No such file"), "{only}, {why}: {text}");
            assert!(!calls.exists(), "{only}, cargo ran: {text}");
        }
    };
    // The stand-in store's manifest, but no store.
    // No newline after the last line: it is checked all the same.
    std::fs::write(store.path().join("manifest"), format!("{hash}  a.txt")).unwrap();
    refused(&[("CDO_GATE_TEST_GOLDENS", s)], "no private CDO goldens at");
    std::fs::create_dir(store.path().join("blobs")).unwrap();
    refused(
        &[("CDO_GATE_TEST_GOLDENS", s)],
        "of 1 blobs, 1 missing and 0 damaged in ",
    );
    std::fs::write(store.path().join("blobs").join(&hash), "changed\n").unwrap();
    refused(
        &[("CDO_GATE_TEST_GOLDENS", s)],
        "of 1 blobs, 0 missing and 1 damaged in ",
    );
    // The real rule: this tree's manifest against an empty store.
    let empty = tempfile::tempdir().unwrap();
    std::fs::create_dir(empty.path().join("blobs")).unwrap();
    refused(
        &[
            ("CDO_GATE_TEST_GOLDENS", ""),
            ("ALSEM_CDO_GOLDENS", empty.path().to_str().unwrap()),
        ],
        " missing and 0 damaged in ",
    );
    // A whole store passes the check; l4 reads none, so none is checked.
    std::fs::write(store.path().join("blobs").join(&hash), blob).unwrap();
    for only in ["output", "l4"] {
        let (_, text) = gate(only, &[("CDO_GATE_TEST_GOLDENS", s)]);
        assert!(
            !text.contains("FAILED: the private CDO goldens"),
            "{only}: {text}"
        );
        assert_eq!(
            text.contains(&format!("cdo-gate: private CDO goldens: {s}")),
            only == "output",
            "{only}: {text}"
        );
    }
}
