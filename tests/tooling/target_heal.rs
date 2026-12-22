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
    // .rmeta stub, a build script's output, an incremental lock, cargo's locks,
    // rustc's link temporaries, and any file of an unfinished incremental session
    // (`s-*-working/`: rustc never loads one; R1, probes.md section 7).
    write(&d.join(".fingerprint/b-2/bin-b"), b"");
    write(&d.join(".fingerprint/b-2/bin-b.json"), b"{}");
    write(&d.join("deps/libb-2.rmeta"), b"");
    write(&d.join("build/s-3/output"), b"");
    write(&d.join("incremental/a-x/s-1.lock"), b"");
    write(&d.join("deps/a-1.a.abc-cgu.0.rcgu.o"), b"");
    write(
        &d.join("incremental/a-x/s-2-working/dep-graph.part.bin"),
        b"",
    );
    // Reported only: a split-DWARF file.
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
    exec(&d.join("build/s-3/build-script-build"), b"");
    exec(&d.join("examples/ex-9"), b"");
    let (damage, odd) = scan(&d);
    assert_eq!(
        damage,
        [
            "build/s-3/build-script-build",
            "build/s-3/out/gen.o",
            "deps/g-8",
            "deps/h-9.o",
            "deps/libc-4.rlib",
            "deps/libd-5.a",
            "deps/libe-6.so",
            "deps/libf-7.rmeta",
            "examples/ex-9",
            "incremental/a-x/s-1/dep-graph.bin",
        ]
    );
    assert_eq!(odd, ["deps/a-1.dwo"]);
}

/// A folder that cannot be read is damage (fail closed), never skipped: the scan
/// cannot tell what it holds.
#[test]
fn an_unreadable_folder_is_damage() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("debug");
    profile(&d);
    write(&d.join("deps/sub/x.rlib"), b"rlib");
    std::fs::set_permissions(d.join("deps/sub"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let (damage, _) = scan(&d);
    std::fs::set_permissions(d.join("deps/sub"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(damage, ["<unreadable: deps/sub>"]);
}

/// ⟨R1⟩ A real interrupted session, as rustc 1.96 left it when killed mid-build
/// (probes.md section 7): its `-working` folder with an emptied object file and an
/// emptied work-products file, beside a finalized session and both locks. Nothing
/// of it is damage, so a stop-now kill costs no reset (the next rustc deletes the
/// folder; it loads only finalized sessions).
#[test]
fn an_interrupted_incremental_session_is_no_damage() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("debug");
    profile(&d);
    let inc = d.join("incremental/slow-2zjmzpg2x70ld");
    write(&inc.join("s-hozzgfd6z0-0zi4p98.lock"), b"");
    write(
        &inc.join("s-hozzgfd6z0-0zi4p98-9f8nfevrssnxac1ab2a1gw4y5/dep-graph.bin"),
        b"graph",
    );
    write(&inc.join("s-hozzgyf8p3-13sgdk5.lock"), b"");
    let w = inc.join("s-hozzgyf8p3-13sgdk5-working");
    write(&w.join("00tb00apk6ov0kpglakwzbtaz.o"), b"");
    write(&w.join("work-products.bin"), b"");
    write(&w.join("6xp7bnj91ve1mfrmctdikbucq.o"), b"obj");
    assert_eq!(scan(&d), (vec![], vec![]));
    // The same empty object in a finalized session is damage.
    write(
        &inc.join("s-hozzgfd6z0-0zi4p98-9f8nfevrssnxac1ab2a1gw4y5/x.o"),
        b"",
    );
    assert_eq!(scan(&d).0.len(), 1);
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

/// The 2026-12-11 case: a zero-size output under a marker of THIS boot: the folder
/// is reset anyway. A truncated but non-empty output is caught by the boot rule
/// (a crash), or by the abandoned-record rule (a killed entry; below); cargo marks
/// a unit dirty before it compiles it, so a killed cargo leaves nothing
/// fresh-looking either.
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
        r.text
            .contains("1 empty or unreadable output(s), e.g. deps/a-1.o"),
        "{}",
        r.text
    );
    assert!(!d.join("deps").exists(), "{}", r.text);
}

/// An in-flight record whose process is gone (a gate entry killed while it built)
/// resets the folder, even under a current marker; a live process's record does
/// not, and `done` removes only its owner's record, never a dead one's.
#[test]
fn an_abandoned_build_record_resets() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    marker(&d, BOOT);
    let me = crate::clean_env::test_process_mark();
    write(&d.join(format!(".heal-inflight/{me}")), b"");
    let r = heal(td, &["dev"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        d.join("deps/liba-1.rlib").exists(),
        "a live record reset: {}",
        r.text
    );
    // A narrower run of another owner ended well: the dead record stays.
    write(&d.join(".heal-inflight/999999999.1"), b"");
    let td_s = td.to_str().unwrap();
    let r = th(
        &["done", "--target-dir", td_s, "--owner", "1", "dev"],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        d.join(".heal-inflight/999999999.1").exists(),
        "a dead record was cleared"
    );
    let r = heal(td, &["dev"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(r.text.contains("killed or crashed"), "{}", r.text);
    assert!(!d.join("deps").exists(), "{}", r.text);
    assert!(!d.join(".heal-inflight").exists(), "{}", r.text);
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
        let lock = d.parent().unwrap().join(".heal-release.lock");
        assert!(lock.exists(), "{lock:?}: {}", r.text);
    }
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

/// The variables GitHub sets on its own runners (TLS-316: both are needed).
const HOSTED: [(&str, &str); 2] = [
    ("GITHUB_ACTIONS", "true"),
    ("RUNNER_ENVIRONMENT", "github-hosted"),
];

/// ⟨TLS-316⟩ Only a GitHub-hosted runner skips the boot rule: a profile checked under
/// another boot is kept there, and reset with either variable alone (an accidental
/// export) or on a self-hosted runner.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[test]
fn only_a_hosted_runner_drops_the_boot_rule() {
    for (env, kept) in [
        (&HOSTED[..], true),
        (&HOSTED[..1], false),
        (&HOSTED[1..], false),
        (
            &[HOSTED[0], ("RUNNER_ENVIRONMENT", "self-hosted")][..],
            false,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("debug");
        profile(&d);
        marker(&d, BOOT);
        let r = th(
            &["heal", "--target-dir", dir.path().to_str().unwrap(), "dev"],
            Some(NEXT_BOOT),
            env,
        );
        assert_eq!(r.code, Some(0), "{env:?}: {}", r.text);
        assert_eq!(
            d.join("deps/liba-1.rlib").exists(),
            kept,
            "{env:?}: {}",
            r.text
        );
    }
}

/// On a GitHub-hosted runner only the zero-size check runs: no marker is needed (the
/// restored cache comes from a finished build), an empty output still resets.
#[test]
fn ci_checks_only_empty_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    let td_s = td.to_str().unwrap();
    let r = th(&["heal", "--target-dir", td_s, "dev"], None, &HOSTED);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(d.join("deps/liba-1.rlib").exists(), "{}", r.text);
    write(&d.join("deps/libz-1.rlib"), b"");
    let r = th(&["heal", "--target-dir", td_s, "dev"], None, &HOSTED);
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
    for h in [
        "TARGET_HEAL_BOOT_ID",
        "TARGET_HEAL_TEST",
        "TARGET_HEAL_TEST_POINT",
    ] {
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
    let td = dir.path().join("t");
    let td_s = td.to_str().unwrap().to_string();
    let run = |args: &[&str], extra: &[(&str, &str)], unset: bool| {
        let mut cmd = crate::clean_env::command("python3");
        cmd.arg(SCRIPT)
            .args(args)
            .current_dir(&ws)
            .env("TARGET_HEAL_TEST", "1")
            .env("TARGET_HEAL_BOOT_ID", BOOT)
            .env("CARGO_HOME", dir.path().join("cargo-home"));
        if unset {
            cmd.env_remove("CARGO_TARGET_DIR");
        }
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let heal = ["heal", "--target-dir", td_s.as_str(), "dev"];
    // A given target dir is checked too (r1, sol): the layout comes first.
    for args in [&["resolve"][..], &heal[..]] {
        let (code, text) = run(
            args,
            &[("CARGO_BUILD_TARGET", "x86_64-unknown-linux-gnu")],
            false,
        );
        assert_eq!(code, Some(5), "{args:?}: {text}");
        assert!(text.contains("CARGO_BUILD_TARGET is set"), "{text}");
        let (code, text) = run(args, &[("CARGO_BUILD_BUILD_DIR", "/tmp/elsewhere")], false);
        assert_eq!(code, Some(5), "{args:?}: {text}");
    }
    // No target dir given: `heal` refuses (exit 2), never guesses; and under the
    // test switch `resolve` never falls back to cargo (r1, Fable I4).
    let (code, text) = run(&["heal", "dev"], &[], false);
    assert_eq!(code, Some(2), "{text}");
    let (code, text) = run(&["resolve"], &[], true);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("never guessed"), "{text}");
    assert!(!td.exists());
    for key in ["target = \"x86_64-unknown-linux-gnu\"", "build-dir = \"b\""] {
        write(
            &ws.join(".cargo/config.toml"),
            format!("[build]\n{key}\n").as_bytes(),
        );
        let (code, text) = run(&["resolve"], &[("CARGO_TARGET_DIR", "/tmp/t")], false);
        assert_eq!(code, Some(5), "{key}: {text}");
    }
}

/// `resolve` gives CARGO_TARGET_DIR made absolute from the caller's folder (as
/// cargo reads it), not the git top-level's `target/`.
#[test]
fn resolve_names_cargos_dir() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let out = crate::clean_env::command("python3")
        .arg(SCRIPT)
        .arg("resolve")
        .current_dir(&ws)
        .env("CARGO_HOME", dir.path().join("cargo-home"))
        .env("CARGO_TARGET_DIR", "rel/t")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let real = std::fs::canonicalize(&ws).unwrap().join("rel/t");
    let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(
        got == ws.join("rel/t").to_str().unwrap() || got == real.to_str().unwrap(),
        "{got}"
    );
}

/// A live cargo holds its locks: the reset waits for it, and past `--wait` stops
/// (exit 3) with nothing moved.
#[test]
fn a_reset_never_runs_under_a_live_cargo() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    let holder = hold_lock(&d.join(".cargo-build-lock"), "-x");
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
    drop(holder);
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
    // Not executable.
    std::fs::remove_file(&bin).unwrap();
    write(&bin, b"\x7fELF built");
    let r = snap(&stat(&bin), &dst);
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(!dst.exists());
}

/// ⟨r1, sol⟩ The copy is taken under cargo's own artifact lock: a cargo that holds
/// it (relinking the file between its return and the copy: a substitution before
/// the first stat) makes the snapshot refuse, with the holder named.
#[test]
fn snapshot_refuses_under_cargos_artifact_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("release-fast");
    profile(&d);
    let bin = d.join("alsem");
    exec(&bin, b"\x7fELF built");
    let at = {
        let r = th(&["stat", bin.to_str().unwrap()], Some(BOOT), &[]);
        r.text.trim().to_string()
    };
    let holder = hold_lock(&d.join(".cargo-artifact-lock"), "-x");
    let dst = dir.path().join("out/alsem");
    let r = th(
        &[
            "snapshot",
            "--stat",
            &at,
            bin.to_str().unwrap(),
            dst.to_str().unwrap(),
        ],
        Some(BOOT),
        &[],
    );
    drop(holder);
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(r.text.contains("another cargo holds"), "{}", r.text);
    assert!(r.text.contains("flock"), "the holder is named: {}", r.text);
    assert!(!dst.exists());
}

/// ⟨r1, item 7⟩ `--elf` (the cache's copies): a real ELF file (/bin/true) is
/// copied and its digest returned; a non-ELF executable is refused.
#[test]
fn snapshot_elf_takes_only_elf_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("release-fast");
    profile(&d);
    let bin = d.join("alsem");
    exec(&bin, &std::fs::read("/bin/true").unwrap());
    let snap = |dst: &Path| {
        let at = th(&["stat", bin.to_str().unwrap()], Some(BOOT), &[]).text;
        th(
            &[
                "snapshot",
                "--elf",
                "--stat",
                at.trim(),
                bin.to_str().unwrap(),
                dst.to_str().unwrap(),
            ],
            Some(BOOT),
            &[],
        )
    };
    let dst = dir.path().join("out/alsem");
    let r = snap(&dst);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert_eq!(
        std::fs::read(&dst).unwrap(),
        std::fs::read("/bin/true").unwrap()
    );
    std::fs::remove_file(&dst).unwrap();
    exec(&bin, b"#!/bin/sh\ntrue\n");
    let r = snap(&dst);
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(r.text.contains("not an ELF"), "{}", r.text);
    assert!(!dst.exists());
}

/// A `flock <how> <path> sleep 30` holder, returned once it holds the lock.
/// ⟨TLS-400⟩ In a process group of its own, which its drop kills whole: `sleep`
/// inherits the lock and the test's output, so killing `flock` alone left both
/// held for 30 s (nextest's LEAK). Drop it to free the lock.
fn hold_lock(path: &Path, how: &str) -> crate::cdo_slot::Reap {
    let child = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(crate::clean_env::command("flock").args([
            how,
            path.to_str().unwrap(),
            "sleep",
            "30",
        ]))
        .spawn()
        .expect("spawn flock"),
    );
    let t0 = std::time::Instant::now();
    while crate::clean_env::command("flock")
        .args(["-n", "-x", path.to_str().unwrap(), "true"])
        .status()
        .unwrap()
        .success()
    {
        assert!(t0.elapsed().as_secs() < 10, "the holder never locked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child
}

/// Whether `path` can be locked exclusive right now (no one holds it).
fn free(path: &Path) -> bool {
    crate::clean_env::command("flock")
        .args(["-n", "-x", path.to_str().unwrap(), "true"])
        .status()
        .unwrap()
        .success()
}

/// ⟨r1, Fable I1⟩ A check that finds nothing to do takes the heal lock SHARED, so
/// it never waits on another entry holding it shared; a reset needs it exclusive,
/// waits, and on a timeout (exit 3) says what it waited on and names the holder.
#[test]
fn a_check_waits_only_to_reset() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    marker(&d, BOOT);
    let peer = hold_lock(&td.join(".heal-debug.lock"), "-s");
    let td_s = td.to_str().unwrap();
    let t0 = std::time::Instant::now();
    let r = th(
        &["heal", "--wait", "5", "--target-dir", td_s, "dev"],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        t0.elapsed().as_secs() < 4,
        "a clean check waited: {}",
        r.text
    );
    write(&d.join("deps/libz-1.rlib"), b"");
    let r = th(
        &["heal", "--wait", "1", "--target-dir", td_s, "dev"],
        Some(BOOT),
        &[],
    );
    drop(peer);
    assert_eq!(r.code, Some(3), "{}", r.text);
    assert!(r.text.contains("waiting up to"), "{}", r.text);
    assert!(
        r.text.contains("held by") && r.text.contains("flock"),
        "{}",
        r.text
    );
    assert!(d.join("deps/liba-1.rlib").exists(), "{}", r.text);
}

/// ⟨r1, item 10⟩ The marker goes before the first move: with the parent read-only
/// the aside cannot be made (the reset fails, exit 4), and the folder is left with
/// no marker and its reset record, so the next check resets it.
#[test]
fn the_marker_goes_before_the_first_move() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("t");
    let d = td.join("debug");
    profile(&d);
    marker(&d, BOOT);
    write(&d.join("deps/libz-1.rlib"), b"");
    // The heal lock exists already (an earlier check made it).
    write(&td.join(".heal-debug.lock"), b"");
    std::fs::set_permissions(&td, std::fs::Permissions::from_mode(0o555)).unwrap();
    let r = heal(&td, &["dev"], BOOT);
    std::fs::set_permissions(&td, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(
        !d.join(".target-heal-boot").exists(),
        "the marker stayed: {}",
        r.text
    );
    assert!(d.join(".heal-resetting").exists(), "{}", r.text);
    let r = heal(&td, &["dev"], BOOT);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        !d.join("deps").exists() && !d.join(".heal-resetting").exists(),
        "{}",
        r.text
    );
}

/// ⟨r1, item 10⟩ A reset killed at each step (after its records and markers, after
/// the fingerprints moved) leaves its record, so the next check resets again: in
/// the full mode and on CI too (the record does not depend on the boot id).
#[test]
fn a_killed_reset_is_done_again_in_every_mode() {
    for (point, ci) in [
        ("marker-unlinked", false),
        ("fingerprints-moved", false),
        ("marker-unlinked", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let td = dir.path();
        let d = td.join("debug");
        profile(&d);
        write(&d.join("deps/libz-1.rlib"), b"");
        let td_s = td.to_str().unwrap();
        let die = format!("{point}:die");
        let mut env = vec![("TARGET_HEAL_TEST_POINT", die.as_str())];
        if ci {
            env.extend(HOSTED);
        }
        let r = th(&["heal", "--target-dir", td_s, "dev"], Some(BOOT), &env);
        assert_eq!(r.code, Some(9), "{point}: {}", r.text);
        assert!(d.join(".heal-resetting").exists(), "{point}: {}", r.text);
        // Only the record says so on CI: no empty output is left once moved.
        std::fs::remove_file(d.join("deps/libz-1.rlib")).ok();
        let env: Vec<_> = env
            .into_iter()
            .filter(|(k, _)| *k != "TARGET_HEAL_TEST_POINT")
            .collect();
        let r = th(&["heal", "--target-dir", td_s, "dev"], Some(BOOT), &env);
        assert_eq!(r.code, Some(0), "{point}: {}", r.text);
        assert!(
            r.text.contains("did not finish"),
            "{point} ci={ci}: {}",
            r.text
        );
        assert!(!d.join(".heal-resetting").exists(), "{point}: {}", r.text);
    }
}

/// ⟨r1, item 10⟩ After a reset the lock goes back to shared and the check runs
/// again: a peer's reset that started and died in that gap (here: its record
/// appears while this check pauses after the downgrade) is seen and done again.
#[test]
fn the_check_runs_again_after_the_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path();
    let d = td.join("debug");
    profile(&d);
    let gate = dir.path().join("go");
    let spec = format!("downgraded:pause:{}", gate.display());
    let mut cmd = crate::clean_env::command("python3");
    cmd.arg(SCRIPT)
        .args(["heal", "--target-dir", td.to_str().unwrap(), "dev"])
        .env("TARGET_HEAL_TEST", "1")
        .env("TARGET_HEAL_BOOT_ID", BOOT)
        .env("TARGET_HEAL_TEST_POINT", &spec)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = cmd.spawn().unwrap();
    let reached = dir.path().join("go.reached");
    let t0 = std::time::Instant::now();
    while !reached.exists() {
        assert!(t0.elapsed().as_secs() < 20, "never reached the downgrade");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // A peer's reset that died after writing its record.
    write(&d.join(".heal-resetting"), b"1\n");
    std::fs::remove_file(&reached).unwrap();
    write(&gate, b"");
    let out = child.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(text.matches(": reset (moved aside").count(), 2, "{text}");
    assert!(!d.join(".heal-resetting").exists(), "{text}");
    assert_eq!(read(&d.join(".target-heal-boot")), format!("{BOOT}\n"));
}

/// ⟨r1, sol blocker 4⟩ Two entries and a timer: a timing starts while entry 1 is
/// quiet in its check (a stand-in cdo-slot starts it at the first `quiet on`).
/// Before entry 1 waits for it, every target lock goes (the heal holder and the
/// build lock), so entry 2 resets the folder meanwhile; after the timing entry 1
/// takes all again and checks again. The same holds when entry 1's check fails
/// (the holder dies): its locks go before the wait, then it refuses.
#[test]
fn a_timed_wait_holds_no_target_lock() {
    for fail in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let s = dir.path().join("scripts");
        std::fs::create_dir_all(&s).unwrap();
        let root = env!("CARGO_MANIFEST_DIR");
        for f in ["build-entry", "target_heal.py"] {
            std::fs::copy(format!("{root}/scripts/{f}"), s.join(f)).unwrap();
        }
        let st = dir.path().join("st");
        std::fs::create_dir_all(&st).unwrap();
        exec(
            &s.join("cdo-slot"),
            format!(
                "#!/bin/bash\nd={st}\ncase \"$1\" in\n\
                 probe) echo 'held=0 own=0 timed=0 small=0' ;;\n\
                 quiet) if [ \"$2\" = on ] && [ ! -e $d/made ]; then : > $d/made; : > $d/timing; fi; exit 0 ;;\n\
                 enter) if [ \"$2\" = --wait ]; then : > $d/waiting\n\
                   for i in $(seq 1 600); do [ -e $d/timing ] || exit 0; sleep 0.05; done; exit 6; fi\n\
                   [ -e $d/timing ] && exit 3; exit 0 ;;\nesac\nexit 0\n",
                st = st.display()
            )
            .as_bytes(),
        );
        let td = dir.path().join("t");
        let d = td.join("debug");
        profile(&d);
        marker(&d, BOOT);
        let build_lock = td.join(".cdo-speed-build.lock");
        let script = format!(
            "source {s}/build-entry\n\
             gate_build_lock() {{ exec {{gate_build_lock_fd}}>>{bl}; flock \"$gate_build_lock_fd\"; }}\n\
             gate_build_unlock() {{ [ -z \"$gate_build_lock_fd\" ] || exec {{gate_build_lock_fd}}>&-; gate_build_lock_fd=\"\"; }}\n\
             build_entry t || exit 1\n\
             heal_target --build-lock t debug || exit 1\n\
             : > {st}/healed\n\
             for i in $(seq 1 600); do [ -e {st}/end ] && break; sleep 0.05; done\n",
            s = s.display(),
            bl = build_lock.display(),
            st = st.display()
        );
        let mut cmd = crate::clean_env::command("bash");
        cmd.args(["-c", &script])
            .env("TARGET_HEAL_TEST", "1")
            .env("TARGET_HEAL_BOOT_ID", BOOT)
            .env("CARGO_TARGET_DIR", &td)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if fail {
            cmd.env("TARGET_HEAL_TEST_POINT", "checked:die");
        }
        let child = cmd.spawn().unwrap();
        let t0 = std::time::Instant::now();
        while !st.join("waiting").exists() {
            assert!(
                t0.elapsed().as_secs() < 20,
                "fail={fail}: never waited for the timing"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // Entry 2, while entry 1 waits: both locks are free, and its reset runs.
        let heal_lock = td.join(".heal-debug.lock");
        let locks_free = free(&heal_lock) && free(&build_lock);
        let r = th(
            &[
                "heal",
                "--force",
                "--wait",
                "5",
                "--target-dir",
                td.to_str().unwrap(),
                "dev",
            ],
            Some(BOOT),
            &[],
        );
        std::fs::remove_file(st.join("timing")).unwrap();
        if !fail {
            let t0 = std::time::Instant::now();
            while !st.join("healed").exists() {
                assert!(t0.elapsed().as_secs() < 20, "entry 1 never went on");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // Entry 1 holds both again for its build.
            assert!(
                !free(&heal_lock) && !free(&build_lock),
                "entry 1 holds no lock"
            );
            write(&st.join("end"), b"");
        }
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(
            locks_free,
            "fail={fail}: a lock was held through the timed wait: {text}"
        );
        assert_eq!(r.code, Some(0), "fail={fail}: entry 2: {}", r.text);
        assert!(r.text.contains("asked to reset"), "{}", r.text);
        assert_eq!(
            out.status.code(),
            Some(if fail { 1 } else { 0 }),
            "fail={fail}: {text}"
        );
    }
}

/// ⟨TLS-325⟩ A CDO hold that began while the entry waited for its locks (a stand-in
/// cdo-slot answers the first `probe --small` free, later ones held) stops it right
/// before its build, with both locks in hand at that probe: exit 69, its in-flight
/// record gone (a left one would reset a healthy folder) and both locks free. An entry that never passed `build_entry`
/// (cdo-gate) is not asked. ⟨TLS-327⟩ A hold with a timing in it stops it too.
#[test]
fn a_hold_that_began_in_the_lock_wait_leaves_no_record() {
    let entry = "build_entry t || exit 1";
    for (admitted, timed, want) in [(entry, 0, 69), (entry, 1, 69), (":", 0, 0)] {
        let dir = tempfile::tempdir().unwrap();
        let s = dir.path().join("scripts");
        std::fs::create_dir_all(&s).unwrap();
        for f in ["build-entry", "target_heal.py"] {
            let from = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("scripts")
                .join(f);
            std::fs::copy(from, s.join(f)).unwrap();
        }
        exec(
            &s.join("cdo-slot"),
            b"#!/bin/bash\n[ \"$1\" = probe ] || exit 0\nd=$(dirname \"$0\")\n\
              if [ -e \"$d/asked\" ]; then\n\
              for l in .heal-debug.lock build.lock; do flock -n -E 75 -x \"$d/../t/$l\" true; echo \"$l $?\" >>\"$d/locks\"; done\n\
              echo \"held=1 own=0 timed=$T327 small=1\"; echo 'held by land (x)'\n\
              else : >\"$d/asked\"; echo 'held=0 own=0 timed=0 small=1'; fi\n",
        );
        let td = dir.path().join("t");
        let d = td.join("debug");
        profile(&d);
        marker(&d, BOOT);
        let build_lock = td.join("build.lock");
        let script = format!(
            "source {s}/build-entry\n\
             gate_build_lock() {{ exec {{fd}}>>{bl}; flock \"$fd\"; }}\n\
             gate_build_unlock() {{ exec {{fd}}>&-; }}\n\
             {admitted}\nheal_target --build-lock t debug || exit 1\n\
             [ -n \"$(ls {d}/.heal-inflight)\" ] || exit 7\nheal_done\necho built\n",
            s = s.display(),
            bl = build_lock.display(),
            d = d.display(),
        );
        let out = crate::clean_env::command("bash")
            .args(["-c", &script])
            .env("T327", timed.to_string())
            .env("TARGET_HEAL_TEST", "1")
            .env("TARGET_HEAL_BOOT_ID", BOOT)
            .env("CARGO_TARGET_DIR", &td)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(want), "{admitted} {timed}: {text}");
        assert_eq!(text.contains("built"), want == 0, "{text}");
        let says = "t: local build not started: the CDO slot is held by land (x), and this";
        assert_eq!(text.contains(says), want == 69, "{text}");
        let records = std::fs::read_dir(d.join(".heal-inflight")).map_or(0, |r| r.count());
        assert_eq!(
            records, 0,
            "{admitted}: the in-flight record stayed: {text}"
        );
        let locks = std::fs::read_to_string(s.join("locks")).unwrap_or_default();
        let held = [".heal-debug.lock 75\nbuild.lock 75\n", ""];
        assert_eq!(locks, held[usize::from(want == 0)], "at the last probe");
        assert!(free(&build_lock), "the build lock stayed");
        assert!(free(&td.join(".heal-debug.lock")), "the heal lock stayed");
        assert_eq!(s.join("asked").exists(), want == 69, "{text}");
    }
}

/// ⟨r1, Fable I1⟩ The heal lock is held by `hold`, never by the entry's shell: a
/// child the entry leaks (a cargo, a test binary) inherits no lock, so once the
/// entry ends the lock is free, the child still running. And `hold` keeps it shared
/// only while its owner lives.
#[test]
fn an_entrys_children_inherit_no_heal_lock() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("t");
    profile(&td.join("debug"));
    let pidfile = dir.path().join("child.pid");
    let script = format!(
        "source {be}\nheal_target t debug || exit 1\n[ -n \"$heal_holder\" ] || exit 7\n\
         sleep 30 >/dev/null 2>&1 & echo $! > {pid}\n",
        be = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry"),
        pid = pidfile.display()
    );
    let out = crate::clean_env::command("bash")
        .args(["-c", &script])
        .env("TARGET_HEAL_TEST", "1")
        .env("TARGET_HEAL_BOOT_ID", BOOT)
        .env("CARGO_TARGET_DIR", &td)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pid = read(&pidfile).trim().to_string();
    let lock = td.join(".heal-debug.lock");
    let t0 = std::time::Instant::now();
    let freed = loop {
        if free(&lock) {
            break true;
        }
        if t0.elapsed().as_secs() >= 10 {
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let alive = std::path::Path::new(&format!("/proc/{pid}")).exists();
    let _ = crate::clean_env::command("kill").arg(&pid).status();
    assert!(alive, "the leaked child ended early");
    assert!(freed, "the leaked child holds the heal lock");
}

/// `source build-entry`, then `body`, in bash under the boot hook with `td` as
/// cargo's target dir; killed after `limit_s`. (exit code, stderr, seconds taken).
fn entry_run(td: &Path, body: &str, limit_s: u64) -> (Option<i32>, String, f64) {
    use std::os::unix::process::CommandExt;
    let script = format!(
        "source {be}\n{body}",
        be = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-entry")
    );
    let mut child = crate::clean_env::command("bash")
        .args(["-c", &script])
        .env("TARGET_HEAL_TEST", "1")
        .env("TARGET_HEAL_BOOT_ID", BOOT)
        .env("CARGO_TARGET_DIR", td)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let t0 = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() && t0.elapsed().as_secs() < limit_s {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let took = t0.elapsed().as_secs_f64();
    if child.try_wait().unwrap().is_none() {
        // The whole group: the entry and a holder it left stopped.
        let _ = crate::clean_env::command("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .status();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        took,
    )
}

/// ⟨r2, sol⟩ The holder is a lease: once it is gone (killed after `held`) the entry
/// stops at its next lease check (heal_done here) with exit 2, and keeps its
/// in-flight record, so the next check resets the folder.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[test]
fn an_entry_whose_holder_dies_stops() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("t");
    profile(&td.join("debug"));
    let (code, text, _) = entry_run(
        &td,
        "heal_target t debug || exit 1\n[ -n \"$heal_holder\" ] || exit 7\n\
         kill -KILL \"$heal_holder\"; sleep 0.3\nheal_done\nexit 0\n",
        30,
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("ended: the folders were not held"), "{text}");
    let records = std::fs::read_dir(td.join("debug/.heal-inflight"))
        .unwrap()
        .count();
    assert_eq!(records, 1, "the in-flight record went: {text}");
}

/// ⟨fix check, Fable⟩ The lease names the holder by PID and start time: a live
/// process on the holder's PID that started at another time (a reused PID) is not
/// the holder, and the entry stops (exit 2). The process is not the entry's child.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md (F4).
#[test]
fn a_reused_holder_pid_is_no_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text, _) = entry_run(
        dir.path(),
        "p=$(sh -c 'sleep 30 >/dev/null 2>&1 & echo $!')\n\
         heal_holder=$p heal_holder_start=1\nheal_lease t; rc=$?\nkill \"$p\"; exit $rc\n",
        20,
    );
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("the folders were not held"), "{text}");
}

/// ⟨r2, sol⟩ heal_release is bounded: a holder that does not end on TERM (it
/// ignores it) is KILLed after the 5 s wait and reaped, so the entry goes on. And a
/// STOPPED holder ends too, its lock free (bash's `wait` continues a stopped child
/// when job control is off, so TERM then ends it; the KILL is the backstop).
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[test]
fn heal_release_ends_a_stopped_holder() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text, took) = entry_run(
        dir.path(),
        "( trap '' TERM; exec sleep 60 ) & heal_holder=$!\nsleep 0.3\nheal_release\nexit 0\n",
        20,
    );
    assert_eq!(code, Some(0), "took {took:.1} s: {text}");
    assert!(took < 15.0, "took {took:.1} s");
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("t");
    profile(&td.join("debug"));
    let (code, text, took) = entry_run(
        &td,
        "heal_target t debug || exit 1\n[ -n \"$heal_holder\" ] || exit 7\n\
         kill -STOP \"$heal_holder\"\nheal_release\nexit 0\n",
        30,
    );
    assert_eq!(code, Some(0), "took {took:.1} s: {text}");
    assert!(took < 20.0, "took {took:.1} s");
    assert!(free(&td.join(".heal-debug.lock")), "{text}");
}

/// ⟨r2, sol⟩ `hold` watches its owner while it waits for the locks too: the owner
/// ends during the wait (a reset waits for the heal lock exclusive, held by a peer)
/// and the holder fails at once (exit 4), not at the end of its 60 s wait.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[test]
fn hold_ends_when_its_owner_ends_during_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("t");
    profile(&td.join("debug"));
    // No marker: the check must reset, so it waits for the lock exclusive.
    // A peer holding it shared: flock and its sleep in a group of their own, ended
    // together below (killing flock alone leaves the sleep with the test's output).
    let lock = td.join(".heal-debug.lock");
    let mut peer = {
        use std::os::unix::process::CommandExt;
        crate::clean_env::command("flock")
            .args(["-s", lock.to_str().unwrap(), "sleep", "30"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let t0 = std::time::Instant::now();
    while free(&lock) {
        assert!(t0.elapsed().as_secs() < 10, "the peer never locked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut owner = crate::clean_env::command("sleep")
        .arg("30")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let err = dir.path().join("holder.err");
    let mut holder = crate::clean_env::command("python3")
        .arg(SCRIPT)
        .args(["hold", "--wait", "60", "--target-dir"])
        .arg(&td)
        .args(["--owner", &owner.id().to_string(), "dev"])
        .env("TARGET_HEAL_TEST", "1")
        .env("TARGET_HEAL_BOOT_ID", BOOT)
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    // The owner ends only once the holder says it waits for the lock.
    let t0 = std::time::Instant::now();
    while !std::fs::read_to_string(&err)
        .unwrap_or_default()
        .contains("waiting up to")
    {
        assert!(
            t0.elapsed().as_secs() < 20 && holder.try_wait().unwrap().is_none(),
            "the holder never waited: {}",
            std::fs::read_to_string(&err).unwrap_or_default()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    owner.kill().unwrap();
    owner.wait().unwrap();
    let t0 = std::time::Instant::now();
    while holder.try_wait().unwrap().is_none() && t0.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let took = t0.elapsed().as_secs_f64();
    let _ = holder.kill();
    let out = holder.wait_with_output().unwrap();
    let _ = crate::clean_env::command("kill")
        .args(["-KILL", "--", &format!("-{}", peer.id())])
        .status();
    let _ = peer.wait();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        std::fs::read_to_string(&err).unwrap_or_default()
    );
    assert!(took < 10.0, "took {took:.1} s: {text}");
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(
        text.contains("failed 4") && text.contains("ended while waiting"),
        "{text}"
    );
}

/// ⟨r2, sol⟩ macOS is report-only even on a GitHub-hosted runner:
/// `hold` answers `unchecked` and reads nothing under /proc (any /proc read fails
/// loudly here). Run in-process with `sys.platform` set to darwin.
///
/// Proof (with Edit, reverted): /work/.al-sem/tools-notes/tls308/proofs.md.
#[test]
fn macos_ci_is_report_only_and_needs_no_proc() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("t");
    profile(&td.join("release"));
    let code = format!(
        "import builtins, os, sys\n\
         sys.path.insert(0, {s:?})\n\
         import target_heal as th\n\
         real = builtins.open\n\
         def guarded(p, *a, **k):\n    \
             if str(p).startswith('/proc'):\n        raise AssertionError('read ' + str(p))\n    \
             return real(p, *a, **k)\n\
         builtins.open = guarded\n\
         sys.platform = 'darwin'\n\
         sys.exit(th.main(['hold', '--target-dir', {td:?}, '--owner', str(os.getppid()), 'release']))\n",
        s = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts"),
        td = td.to_str().unwrap()
    );
    let out = crate::clean_env::command("python3")
        .args(["-c", &code])
        .envs(HOSTED)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let text = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(stdout.lines().next(), Some("unchecked"), "{text}");
    assert!(text.contains("not checked on this host"), "{text}");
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
    // ⟨TLS-478⟩ With no Cargo.lock nothing says which packages are the repo's own.
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(r.text.contains("Cargo.lock"), "{}", r.text);
    assert_eq!(std::fs::read_dir(&wt).unwrap().count(), 0, "{}", r.text);
    write(&wt.join("Cargo.lock"), b"package = []\n");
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
    let mut staged: Vec<_> = std::fs::read_dir(&wt)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    staged.sort();
    assert_eq!(
        staged,
        ["Cargo.lock", "target"],
        "a staging folder was left"
    );
    let r = th(
        &["seed", src.to_str().unwrap(), dst.to_str().unwrap()],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(4), "{}", r.text);
    assert!(r.text.contains("exists"), "{}", r.text);
}

/// ⟨TLS-478⟩ Real cargo: a worktree seeded from another checkout's newer build compiles its
/// own packages, though its sources are older than that build. Nothing of them is copied
/// (records, outputs, the finished binary); a dependency's unit is.
///
/// Proof (2026-12-22): without the `drop_own_packages` call cargo built nothing and
/// "1" ran; with the profile's top-level files kept, `app` was listed as copied.
#[test]
fn a_seeded_worktree_compiles_its_own_packages() {
    let dir = tempfile::tempdir().unwrap();
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let checkout = |name: &str, says: u32| {
        let c = dir.path().join(name);
        for (file, text) in [
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                 [dependencies]\nown-part = { path = \"part\" }\n[workspace]\n"
                    .to_string(),
            ),
            (
                "src/main.rs",
                "fn main() { println!(\"{}\", own_part::says()); }\n".to_string(),
            ),
            (
                "part/Cargo.toml",
                "[package]\nname = \"own-part\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"
                    .to_string(),
            ),
            (
                "part/src/lib.rs",
                format!("pub fn says() -> u32 {{ {says} }}\n"),
            ),
            // The repo's toolchain, whichever machine runs this test.
            (
                "rust-toolchain.toml",
                read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("rust-toolchain.toml")),
            ),
        ] {
            let p = c.join(file);
            write(&p, text.as_bytes());
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(hour_ago).unwrap();
        }
        c
    };
    let cargo = |c: &Path, args: &[&str]| {
        let out = crate::clean_env::command("cargo")
            .args(args)
            .arg("--offline")
            .current_dir(c)
            .env("CARGO_TARGET_DIR", c.join("target"))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(out.status.success(), "{err}");
        (String::from_utf8_lossy(&out.stdout).trim().to_string(), err)
    };
    let (one, two) = (checkout("one", 1), checkout("two", 2));
    assert_eq!(cargo(&one, &["run"]).0, "1");
    cargo(&two, &["generate-lockfile"]);
    let built = one.join("target/debug");
    marker(&built, BOOT);
    write(&built.join(".fingerprint/a-1/lib-a"), b"0123456789abcdef");
    write(&built.join("deps/liba-1.rlib"), b"rlib");

    // A `cp` without `--reflink=always`, so the test says something on every filesystem.
    let bin = dir.path().join("bin");
    exec(
        &bin.join("cp"),
        b"#!/bin/sh\nexec /bin/cp -a \"$3\" \"$4\"\n",
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let r = th(
        &[
            "seed",
            one.join("target").to_str().unwrap(),
            two.join("target").to_str().unwrap(),
        ],
        Some(BOOT),
        &[("PATH", &path)],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    let seeded = two.join("target/debug");
    assert!(seeded.join("deps/liba-1.rlib").exists(), "{}", r.text);
    assert!(seeded.join(".fingerprint/a-1/lib-a").exists());
    let mut left = Vec::new();
    for sub in ["", ".fingerprint", "deps"] {
        for e in std::fs::read_dir(seeded.join(sub)).unwrap() {
            let n = e.unwrap().file_name().into_string().unwrap();
            if n.contains("app") || n.contains("own") {
                left.push(n);
            }
        }
    }
    let (says, err) = cargo(&two, &["run"]);
    assert_eq!(says, "2", "another checkout's own-part ran: {err}");
    assert!(left.is_empty(), "copied: {left:?}");
}

/// ⟨r1, Fable I5⟩ No profile of the source is a clean one of this boot (right
/// after a reboot): nothing is seeded, it says so, exits 0, and leaves nothing
/// (no target/, no stage); a stage a killed seed left is removed.
#[test]
fn seed_with_no_trusted_source_seeds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    profile(&src.join("debug"));
    marker(&src.join("debug"), NEXT_BOOT);
    let wt = dir.path().join("wt");
    std::fs::create_dir_all(wt.join(".target-seeding-999999999-1/debug")).unwrap();
    write(&wt.join("Cargo.lock"), b"package = []\n");
    let dst = wt.join("target");
    let r = th(
        &["seed", src.to_str().unwrap(), dst.to_str().unwrap()],
        Some(BOOT),
        &[],
    );
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        r.text
            .contains("nothing seeded: no current-boot clean source; the first build is cold"),
        "{}",
        r.text
    );
    let left: Vec<_> = std::fs::read_dir(&wt)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["Cargo.lock"], "{}", r.text);
}

/// prune-worktrees' reclaim: each profile reset under the locks (cargo's lock
/// files stay where a waiting cargo expects them, the same inodes), one a reset or
/// an early kill left with lock files and no `.fingerprint/` included. Nothing else
/// is touched (no catch-all sweep): a top-level lock file, logs, a folder that is
/// no profile.
#[test]
fn reclaim_frees_the_output_and_keeps_cargos_locks() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("target");
    let d = td.join("debug");
    profile(&d);
    let lock_ino = ino(&d.join(".cargo-lock"));
    let bare = td.join("gate-release/release-fast");
    for l in LOCKS {
        write(&bare.join(l), b"");
    }
    write(&bare.join("deps/x.rlib"), b"x");
    let bare_ino = ino(&bare.join(".cargo-build-lock"));
    write(&td.join("gate-release/.cdo-speed-build.lock"), b"");
    write(&td.join("cdo-gate-logs/run/x.log"), b"log");
    write(&td.join(".rustc_info.json"), b"{}");
    let r = th(&["reclaim", td.to_str().unwrap()], Some(BOOT), &[]);
    assert_eq!(r.code, Some(0), "{}", r.text);
    assert!(
        !d.join("deps").exists() && !bare.join("deps").exists(),
        "{}",
        r.text
    );
    assert_eq!(ino(&d.join(".cargo-lock")), lock_ino);
    assert_eq!(ino(&bare.join(".cargo-build-lock")), bare_ino);
    for kept in [
        "gate-release/.cdo-speed-build.lock",
        "cdo-gate-logs/run/x.log",
        ".rustc_info.json",
    ] {
        assert!(td.join(kept).exists(), "{kept} removed: {}", r.text);
    }
}

/// ⟨r1, sol blocker 2⟩ reclaim never waits for and never touches a profile in use:
/// a cargo holding its build lock (or an entry holding the heal lock) makes it
/// skip that profile at once, its contents and locks as they were.
#[test]
fn reclaim_skips_a_busy_profile() {
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("target");
    let d = td.join("debug");
    profile(&d);
    for lock in [d.join(".cargo-build-lock"), td.join(".heal-debug.lock")] {
        let holder = hold_lock(&lock, "-s");
        let t0 = std::time::Instant::now();
        let r = th(&["reclaim", td.to_str().unwrap()], Some(BOOT), &[]);
        drop(holder);
        assert_eq!(r.code, Some(0), "{}", r.text);
        assert!(t0.elapsed().as_secs() < 10, "it waited: {}", r.text);
        assert!(r.text.contains("in use"), "{}", r.text);
        assert!(d.join("deps/liba-1.rlib").exists(), "{lock:?}: {}", r.text);
    }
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

/// ⟨TLS-307⟩ (T7r) A profile folder aliased below its target root is refused by
/// `hold` (failed 5), as cdo-gate's heal of `cdo` runs it: `target/cdo` ->
/// `target/gate-release/release-fast` (one profile under two build locks). A
/// symlink at the target root itself is fine: every path goes through it.
/// ⟨r1, Fable M4⟩ A dangling link is refused the same way (no traceback), and a live
/// one makes no folder in the other root (the check runs before `makedirs`).
///
/// Proofs (with Edit, reverted): /work/.al-sem/tools-notes/tls307/proofs.md.
#[test]
fn hold_refuses_an_aliased_profile() {
    use std::io::BufRead;
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().join("target");
    std::fs::create_dir_all(td.join("gate-release/release-fast")).unwrap();
    std::os::unix::fs::symlink(td.join("gate-release/release-fast"), td.join("cdo")).unwrap();
    // `hold --target-dir <td> [--target <t>] <profile>`, owned by its own sleeper, kept
    // alive until hold's first line is read (r1 I3), then ended: (exit, all output).
    let hold = |td: &Path, triple: Option<&str>, profile: &str| -> Run {
        let mut owner = crate::clean_env::command("sleep")
            .arg("600")
            .spawn()
            .unwrap();
        let mut cmd = crate::clean_env::command("python3");
        cmd.arg(SCRIPT)
            .args(["hold", "--target-dir"])
            .arg(td)
            .args(["--owner", &owner.id().to_string()]);
        if let Some(t) = triple {
            cmd.args(["--target", t]);
        }
        let mut child = cmd
            .arg(profile)
            .env("TARGET_HEAL_TEST", "1")
            .env("TARGET_HEAL_BOOT_ID", BOOT)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut first = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut first)
            .unwrap();
        let _ = owner.kill();
        let _ = owner.wait();
        let out = child.wait_with_output().unwrap();
        Run {
            code: out.status.code(),
            text: format!("{first}{}", String::from_utf8_lossy(&out.stderr)),
        }
    };
    let r = hold(&td, None, "cdo");
    assert_eq!(r.code, Some(5), "{}", r.text);
    assert!(r.text.contains("failed 5"), "{}", r.text);
    assert!(
        r.text.contains("aliased below the target dir"),
        "{}",
        r.text
    );
    // A dangling link: the same refusal.
    std::os::unix::fs::symlink(dir.path().join("gone"), td.join("debug")).unwrap();
    let r = hold(&td, None, "dev");
    assert_eq!(r.code, Some(5), "{}", r.text);
    assert!(!r.text.contains("Traceback"), "{}", r.text);
    // A live link at the triple level: refused, and no folder made in the other root.
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(&other, td.join("x86")).unwrap();
    let r = hold(&td, Some("x86"), "release-fast");
    assert_eq!(r.code, Some(5), "{}", r.text);
    assert!(
        !other.join("release-fast").exists(),
        "a folder made through the link: {}",
        r.text
    );
    // The control: the root a link (B's folders reached through A), no profile link.
    let link: PathBuf = dir.path().join("A");
    std::os::unix::fs::symlink(td.join("gate-release"), &link).unwrap();
    let r = hold(&link, None, "release-fast");
    assert!(r.text.starts_with("held"), "{}", r.text);
}
