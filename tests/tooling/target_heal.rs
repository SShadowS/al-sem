//! ⟨TLS-308⟩ `scripts/target_heal.py`: a build folder a crash may have damaged is
//! reset before a gate entry builds in it (after a new boot, or on a zero-size
//! output that is never legitimately empty), and the gates copy out only what cargo
//! left. Each test runs the real script on folders written by hand, under the boot
//! id hook (`TARGET_HEAL_BOOT_ID`, honoured only with `TARGET_HEAL_TEST=1`).
//!
//! Real-cargo probes and the discrimination proof of every rule (each break made
//! with Edit, the named test red, reverted, green):
//! /work/.al-sem/tools-notes/tls308/proofs.md.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/target_heal.py");
const BOOT: &str = "11111111-1111-4111-8111-111111111111";
const NEXT_BOOT: &str = "22222222-2222-4222-8222-222222222222";
const LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

struct Run {
    code: Option<i32>,
    text: String,
}

/// `target_heal.py <args>` under `boot` (None: the hook unset) and `extra` env.
fn th(args: &[&str], boot: Option<&str>, extra: &[(&str, &str)]) -> Run {
    let mut cmd = crate::clean_env::command("python3");
    cmd.arg(SCRIPT).args(args);
    if let Some(b) = boot {
        cmd.env("TARGET_HEAL_TEST", "1")
            .env("TARGET_HEAL_BOOT_ID", b);
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn python3 target_heal.py");
    Run {
        code: out.status.code(),
        text: format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// `heal --target-dir <td> <profiles...>` under `boot`.
fn heal(td: &Path, profiles: &[&str], boot: &str) -> Run {
    let td = td.to_str().unwrap();
    let mut args = vec!["heal", "--target-dir", td];
    args.extend_from_slice(profiles);
    th(&args, Some(boot), &[])
}

fn write(p: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn exec(p: &Path, bytes: &[u8]) {
    write(p, bytes);
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A profile folder `d` cargo could have left: one lib unit (`a-1`, its
/// fingerprint and rlib), and cargo's lock files.
fn profile(d: &Path) {
    write(&d.join(".fingerprint/a-1/lib-a"), b"0123456789abcdef");
    write(&d.join("deps/liba-1.rlib"), b"rlib");
    write(&d.join("deps/liba-1.rmeta"), b"rmeta");
    for l in LOCKS {
        write(&d.join(l), b"");
    }
}

fn marker(d: &Path, boot: &str) {
    write(&d.join(".target-heal-boot"), format!("{boot}\n").as_bytes());
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// The inode of `p`: a reset keeps cargo's lock files where they were.
fn ino(p: &Path) -> u64 {
    std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap())
}

/// (damage, odd) as `scan` reports them for profile `d`.
fn scan(d: &Path) -> (Vec<String>, Vec<String>) {
    let r = th(&["scan", d.to_str().unwrap()], Some(BOOT), &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    let v: serde_json::Value = serde_json::from_str(r.text.trim()).expect("scan's JSON line");
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect()
    };
    (list("damage"), list("odd"))
}

/// Every zero-size rule (design r3a): which empty files are damage (they reset the
/// folder), which are only reported (odd), which are legitimate. One fixture holds
/// one file of each kind, so a rule that moves shows up as one file changing list.
#[test]
fn zero_size_rules_tell_damage_from_legitimate() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("debug");
    profile(&d);
    // Legitimate: an emptied fingerprint (an interrupted build), a bin unit's
    // .rmeta stub, a build script's output, an incremental lock, cargo's locks.
    write(&d.join(".fingerprint/b-2/bin-b"), b"");
    write(&d.join(".fingerprint/b-2/bin-b.json"), b"{}");
    write(&d.join("deps/libb-2.rmeta"), b"");
    write(&d.join("build/s-3/output"), b"");
    write(&d.join("incremental/a-x/s-1.lock"), b"");
    // Reported only: rustc's link temporaries, a split-DWARF file.
    write(&d.join("deps/a-1.a.abc-cgu.0.rcgu.o"), b"");
    write(&d.join("deps/a-1.dwo"), b"");
    // Damage, one per rule.
    write(&d.join("deps/libc-4.rlib"), b"");
    write(&d.join("deps/libd-5.a"), b"");
    write(&d.join("deps/libe-6.so"), b"");
    write(&d.join(".fingerprint/f-7/lib-f"), b"x");
    write(&d.join("deps/libf-7.rmeta"), b"");
    exec(&d.join("deps/g-8"), b"");
    write(&d.join("build/s-3/out/gen.o"), b"");
    write(&d.join("deps/h-9.o"), b"");
    write(&d.join("incremental/a-x/s-1/dep-graph.bin"), b"");
    let (damage, odd) = scan(&d);
    assert_eq!(
        damage,
        [
            "build/s-3/out/gen.o",
            "deps/g-8",
            "deps/h-9.o",
            "deps/libc-4.rlib",
            "deps/libd-5.a",
            "deps/libe-6.so",
            "deps/libf-7.rmeta",
            "incremental/a-x/s-1/dep-graph.bin",
        ]
    );
    assert_eq!(odd, ["deps/a-1.a.abc-cgu.0.rcgu.o", "deps/a-1.dwo"]);
}

/// A new boot resets every reused profile once: contents moved aside and deleted,
/// cargo's lock files kept (the same inodes), the marker written. The same boot
/// then trusts the folder; another boot resets it again.
#[test]
fn a_new_boot_resets_once_and_keeps_cargos_locks() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    let lock_ino = ino(&d.join(".cargo-lock"));
    let r = heal(td, &["dev"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.text.contains("no marker of this boot"), "{}", r.text);
    assert!(!d.join("deps").exists() && !d.join(".fingerprint").exists());
    assert_eq!(ino(&d.join(".cargo-lock")), lock_ino, "the lock file moved");
    assert_eq!(read(&d.join(".target-heal-boot")), format!("{BOOT}\n"));
    let left: Vec<_> = std::fs::read_dir(td)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains(".untrusted-"))
        .collect();
    assert!(left.is_empty(), "asides left: {left:?}");

    // Built again: trusted for the rest of this boot.
    profile(&d);
    let r = heal(td, &["dev"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(d.join("deps/liba-1.rlib").exists(), "{}", r.text);
    let r = heal(td, &["dev"], NEXT_BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!d.join("deps/liba-1.rlib").exists(), "{}", r.text);
    assert_eq!(read(&d.join(".target-heal-boot")), format!("{NEXT_BOOT}\n"));
}

/// The 2026-12-11 case: a zero-size output under a marker of THIS boot (a crash
/// inside one boot is not one; a stray zero is): the folder is reset anyway.
/// A truncated but non-empty output is caught only by the boot rule (above).
#[test]
fn an_empty_output_resets_under_a_current_marker() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("cdo");
    profile(&d);
    marker(&d, BOOT);
    write(&d.join("deps/a-1.o"), b"");
    let r = heal(td, &["cdo"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.text.contains("1 empty output(s), e.g. deps/a-1.o"),
        "{}",
        r.text
    );
    assert!(!d.join("deps").exists(), "{}", r.text);
}

/// With `--target T` cargo locks the triple's profile AND the host profile in one
/// run, so they are one set: damage in either resets both, and both get a marker.
#[test]
fn a_cross_target_resets_the_triple_and_host_profiles_together() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let triple = td.join("x86_64-pc-windows-gnu/release");
    let host = td.join("release");
    for d in [&triple, &host] {
        profile(d);
        marker(d, BOOT);
    }
    write(&triple.join("deps/liba-9.rlib"), b"");
    let r = th(
        &[
            "heal",
            "--target-dir",
            td.to_str().unwrap(),
            "--target",
            "x86_64-pc-windows-gnu",
            "release",
        ],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    for d in [&triple, &host] {
        assert!(!d.join("deps").exists(), "{d:?} not reset: {}", r.text);
        assert_eq!(read(&d.join(".target-heal-boot")), format!("{BOOT}\n"));
    }
    let r = th(
        &[
            "lock-paths",
            "--target-dir",
            td.to_str().unwrap(),
            "--target",
            "x86_64-pc-windows-gnu",
            "release",
        ],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(r.text.lines().count(), 2, "{}", r.text);
}

/// A reset killed after it unlinked the markers (or midway through the moves)
/// leaves no marker, so the next entry resets again, and the dead reset's aside is
/// deleted then (never one of a live reset).
#[test]
fn an_interrupted_reset_is_done_again() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    // After step 1/2 of a reset whose process is gone: no marker, a half aside.
    let dead = td.join("debug.untrusted-11111111-999999999-1");
    write(&dead.join(".fingerprint/a-1/lib-a"), b"x");
    let live = td.join(format!(
        "debug.untrusted-11111111-{}-{}",
        std::process::id(),
        crate::clean_env::test_process_mark()
            .split_once('.')
            .unwrap()
            .1
    ));
    std::fs::create_dir_all(&live).unwrap();
    let r = heal(td, &["dev"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!d.join("deps").exists(), "{}", r.text);
    assert!(
        !dead.exists(),
        "the dead reset's aside was kept: {}",
        r.text
    );
    assert!(
        live.exists(),
        "a live process's aside was deleted: {}",
        r.text
    );
    assert_eq!(read(&d.join(".target-heal-boot")), format!("{BOOT}\n"));
}

/// On a GitHub runner only the zero-size check runs: no marker is needed (the
/// restored cache comes from a finished build), an empty output still resets.
#[test]
fn ci_checks_only_empty_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    let ci = [("GITHUB_ACTIONS", "true")];
    let td_s = td.to_str().unwrap();
    let r = th(&["heal", "--target-dir", td_s, "dev"], None, &ci);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(d.join("deps/liba-1.rlib").exists(), "{}", r.text);
    write(&d.join("deps/libz-1.rlib"), b"");
    let r = th(&["heal", "--target-dir", td_s, "dev"], None, &ci);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!d.join("deps").exists(), "{}", r.text);
}

/// The boot id hook is refused outside a test, and both hooks are declared (land
/// refuses to start with a declared hook set).
#[test]
fn the_boot_hook_is_a_declared_test_hook() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().to_str().unwrap();
    let r = th(
        &["heal", "--target-dir", td, "dev"],
        None,
        &[("TARGET_HEAL_BOOT_ID", BOOT)],
    );
    assert_eq!(r.code, Some(6), "{}", r.text);
    assert!(!dir.path().join("debug/.target-heal-boot").exists());
    let out = crate::clean_env::command("python3")
        .args([
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/gate-env"),
            "--test-hooks",
        ])
        .output()
        .unwrap();
    let hooks = String::from_utf8_lossy(&out.stdout);
    for h in ["TARGET_HEAL_BOOT_ID", "TARGET_HEAL_TEST"] {
        assert!(hooks.split_whitespace().any(|w| w == h), "{h}: {hooks}");
    }
}

/// Layouts it cannot lock as cargo does are refused, never guessed: a build dir
/// apart from the target dir, an implicit build.target.
#[test]
fn a_layout_it_cannot_lock_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let run = |extra: &[(&str, &str)]| {
        let mut cmd = crate::clean_env::command("python3");
        cmd.arg(SCRIPT)
            .args(["lock-paths", "dev"])
            .current_dir(&ws)
            .env("TARGET_HEAL_TEST", "1")
            .env("TARGET_HEAL_BOOT_ID", BOOT)
            .env("CARGO_HOME", dir.path().join("cargo-home"));
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (code, text) = run(&[("CARGO_BUILD_TARGET", "x86_64-unknown-linux-gnu")]);
    assert_eq!(code, Some(5), "{text}");
    assert!(text.contains("CARGO_BUILD_TARGET is set"), "{text}");
    let (code, text) = run(&[("CARGO_BUILD_BUILD_DIR", "/tmp/elsewhere")]);
    assert_eq!(code, Some(5), "{text}");
    for key in ["target = \"x86_64-unknown-linux-gnu\"", "build-dir = \"b\""] {
        write(
            &ws.join(".cargo/config.toml"),
            format!("[build]\n{key}\n").as_bytes(),
        );
        let (code, text) = run(&[("CARGO_TARGET_DIR", "/tmp/t")]);
        assert_eq!(code, Some(5), "{key}: {text}");
    }
}

/// A live cargo holds its locks: the reset waits for it, and past `--wait` stops
/// (exit 3) with nothing moved.
#[test]
fn a_reset_never_runs_under_a_live_cargo() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    let mut holder = crate::clean_env::command("flock")
        .args(["-x", d.join(".cargo-build-lock").to_str().unwrap()])
        .args(["sleep", "30"])
        .spawn()
        .expect("spawn flock");
    // The holder has its lock once a non-blocking try fails.
    let t0 = std::time::Instant::now();
    while crate::clean_env::command("flock")
        .args(["-n", d.join(".cargo-build-lock").to_str().unwrap(), "true"])
        .status()
        .unwrap()
        .success()
    {
        assert!(t0.elapsed().as_secs() < 10, "the holder never locked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let r = th(
        &[
            "heal",
            "--wait",
            "1",
            "--target-dir",
            td.to_str().unwrap(),
            "dev",
        ],
        Some(BOOT),
        &[],
    );
    let _ = holder.kill();
    let _ = holder.wait();
    assert_eq!(r.code, Some(3), "{}", r.text);
    assert!(r.text.contains("cargo kept building"), "{}", r.text);
    assert!(d.join("deps/liba-1.rlib").exists(), "{}", r.text);
}

/// The gates time and cache only a private copy of exactly the file cargo left:
/// a relinked file (another inode), a changed one, an empty one, or one under a
/// live cargo is refused (exit 4) and nothing is written.
#[test]
fn snapshot_copies_only_the_file_cargo_left() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("release-fast");
    profile(&d);
    let bin = d.join("alsem");
    exec(&bin, b"\x7fELF built");
    // The key ci-steps passes (`target_heal.py stat`): integer nanoseconds, which
    // must equal the metadata's exactly (coreutils' `stat -c %.9Y` does not).
    let stat = |p: &Path| {
        let r = th(&["stat", p.to_str().unwrap()], Some(BOOT), &[]);
        assert_eq!(r.code, Some(0), "{}", r.text);
        let m = std::fs::metadata(p).unwrap();
        use std::os::unix::fs::MetadataExt;
        let want = format!(
            "{} {} {}",
            m.ino(),
            m.mtime() * 1_000_000_000 + m.mtime_nsec(),
            m.size()
        );
        assert_eq!(r.text.trim(), want);
        want
    };
    let snap = |at: &str, dst: &PathBuf| {
        th(
            &[
                "snapshot",
                "--stat",
                at,
                bin.to_str().unwrap(),
                dst.to_str().unwrap(),
            ],
            Some(BOOT),
            &[],
        )
    };
    let dst = dir.path().join("out/alsem");
    let at = stat(&bin);
    let r = snap(&at, &dst);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(std::fs::read(&dst).unwrap(), b"\x7fELF built");
    assert_eq!(r.text.trim().len(), 64, "a sha256: {}", r.text);
    std::fs::remove_file(&dst).unwrap();
    // Relinked: a new file under the same name.
    std::fs::remove_file(&bin).unwrap();
    exec(&bin, b"\x7fELF built");
    let r = snap(&at, &dst);
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(!dst.exists());
    // Empty.
    exec(&bin, b"");
    let r = snap(&stat(&bin), &dst);
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(!dst.exists());
}

/// seed-target's copy (`seed`): only profiles checked this boot, with no empty
/// output and no unfinished build, are copied; the copy has fresh markers and no
/// lock files, and is published in one rename that never replaces a folder.
#[test]
fn seed_copies_only_trusted_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    for (p, mark) in [
        ("debug", true),
        ("release", false),
        ("cdo", true),
        ("gate-release/release-fast", true),
    ] {
        profile(&src.join(p));
        if mark {
            marker(&src.join(p), BOOT);
        }
    }
    write(&src.join("cdo/deps/a-1.o"), b"");
    write(
        &src.join("gate-release/release-fast/.heal-inflight/1.1"),
        b"",
    );
    let wt = dir.path().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    let dst = wt.join("target");
    let r = th(
        &["seed", src.to_str().unwrap(), dst.to_str().unwrap()],
        Some(BOOT),
        &[],
    );
    if r.code == Some(4) && r.text.contains("reflink") {
        return; // no reflinks here: nothing is published, as the script says
    }
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(dst.join("debug/deps/liba-1.rlib").exists(), "{}", r.text);
    for p in ["release", "cdo", "gate-release"] {
        assert!(!dst.join(p).exists(), "{p} copied: {}", r.text);
    }
    assert_eq!(
        read(&dst.join("debug/.target-heal-boot")),
        format!("{BOOT}\n")
    );
    for l in LOCKS {
        assert!(!dst.join("debug").join(l).exists(), "{l} copied");
    }
    let staged: Vec<_> = std::fs::read_dir(&wt)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(staged, ["target"], "a staging folder was left");
    let r = th(
        &["seed", src.to_str().unwrap(), dst.to_str().unwrap()],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(r.text.contains("exists"), "{}", r.text);
}

/// prune-worktrees' reclaim: each profile reset under the locks (cargo's lock
/// files stay where a waiting cargo expects them), everything else removed.
#[test]
fn reclaim_frees_the_output_and_keeps_cargos_locks() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("target");
    let d = td.join("debug");
    profile(&d);
    let lock_ino = ino(&d.join(".cargo-lock"));
    write(&td.join("cdo-gate-logs/run/x.log"), b"log");
    write(&td.join(".rustc_info.json"), b"{}");
    let r = th(&["reclaim", td.to_str().unwrap()], Some(BOOT), &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(!d.join("deps").exists() && !td.join("cdo-gate-logs").exists());
    assert!(!td.join(".rustc_info.json").exists());
    assert_eq!(ino(&d.join(".cargo-lock")), lock_ino);
}

/// A TRIPWIRE, not a use test: ci.yml's rust-cache steps save a target only after a
/// successful job (no `cache-on-failure`, no `CACHE_ON_FAILURE`), which is why CI
/// runs the zero-size check alone (the action's `post-if` is `success() ||
/// env.CACHE_ON_FAILURE == 'true'`).
#[test]
fn ci_caches_only_finished_builds() {
    let root = env!("CARGO_MANIFEST_DIR");
    let mut steps = 0;
    for e in std::fs::read_dir(format!("{root}/.github/workflows")).unwrap() {
        let p = e.unwrap().path();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            !text.contains("CACHE_ON_FAILURE"),
            "{p:?} sets CACHE_ON_FAILURE"
        );
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if !l.contains("Swatinem/rust-cache") {
                continue;
            }
            steps += 1;
            let indent = l.len() - l.trim_start().len();
            for next in &lines[i + 1..] {
                let ni = next.len() - next.trim_start().len();
                if next.trim().is_empty() || ni < indent || next.trim_start().starts_with("- ") {
                    break;
                }
                assert!(
                    !next.contains("cache-on-failure"),
                    "{p:?}: a rust-cache step sets cache-on-failure: {next}"
                );
            }
        }
    }
    assert!(steps >= 2, "the rust-cache steps moved: {steps}");
}

/// A TRIPWIRE: no script but target_heal.py deletes a cargo target folder (or a
/// profile of one) whole: that unlinks cargo's lock files under a waiting cargo,
/// which then builds into a folder no lock guards (TLS-302's rmtree, TLS-198's
/// drop_target, prune-worktrees' reclaim, seed-target's cleanup, all replaced).
#[test]
fn no_script_deletes_a_cargo_target_whole() {
    let root = env!("CARGO_MANIFEST_DIR");
    let deletes = regex::Regex::new(r"rmtree\(|rm -[a-zA-Z]*r[a-zA-Z]* ").unwrap();
    let names_target = regex::Regex::new(
        r#"CARGO_TARGET_DIR|target_dir|gate_release|release_fast|release-fast|"target"|/target\b|\btarget\b|\$dst\b"#,
    )
    .unwrap();
    let mut hits = vec![];
    for e in std::fs::read_dir(format!("{root}/scripts")).unwrap() {
        let p = e.unwrap().path();
        if !p.is_file() || p.file_name().unwrap() == "target_heal.py" {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        for (i, l) in text.lines().enumerate() {
            let code = l.trim_start();
            if code.starts_with('#') {
                continue;
            }
            if deletes.is_match(l) && names_target.is_match(l) {
                hits.push(format!("{}:{}: {}", p.display(), i + 1, code));
            }
        }
    }
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}
