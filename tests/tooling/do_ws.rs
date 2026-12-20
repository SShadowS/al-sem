//! ⟨TLS-413⟩ `scripts/do-ws`: the live DO workspace, where truth checks run. `$DO_WS`
//! wins; else the ONE `<root>/DO-*/Cloud` (none or several refuse, exit 2); `--stamp`
//! names the checkout's commit and the alsem build (its version AND its bytes). No gate
//! reads it: a gate that judges speed or goldens must not depend on a workspace that moves.
//!
//! Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls413/proofs.md.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/do-ws")
}

/// (exit, stdout, stderr) of do-ws with a clean DO_WS and the given environment.
fn do_ws(args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String, String) {
    let mut c = Command::new(script());
    c.args(args)
        .env_remove("DO_WS")
        .env_remove("ALSEM_DO_WS_ROOT");
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A DO checkout `<root>/DO-<name>/Cloud` (a git repo with app.json); its commit.
fn checkout(root: &Path, name: &str) -> String {
    let ws = root.join(format!("DO-{name}")).join("Cloud");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("app.json"), "{}\n").unwrap();
    crate::git::run(&ws, &["init", "-q", "-b", "master"]);
    crate::git::run(&ws, &["config", "user.name", "t"]);
    crate::git::run(&ws, &["config", "user.email", "t@example.invalid"]);
    crate::git::run(&ws, &["add", "app.json"]);
    crate::git::run(&ws, &["commit", "-qm", "c"]);
    String::from_utf8_lossy(&crate::git::run(&ws, &["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string()
}

#[test]
fn do_ws_finds_the_one_live_checkout_and_stamps_it() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("src");
    let root_s = root.to_str().unwrap();

    // None: a refusal that says what to do.
    std::fs::create_dir_all(&root).unwrap();
    let (code, out, err) = do_ws(&[], &[("ALSEM_DO_WS_ROOT", root_s)]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("no live DO checkout"), "{err}");

    // One: printed.
    let commit = checkout(&root, "aaaa1111");
    let ws = root.join("DO-aaaa1111/Cloud");
    let (code, out, err) = do_ws(&[], &[("ALSEM_DO_WS_ROOT", root_s)]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, format!("{}\n", ws.display()));

    // The stamp: the commit, the version, the binary's bytes.
    let bin = t.path().join("alsem");
    std::fs::write(&bin, "#!/bin/sh\necho 'al-sem 9.9.9'\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, out, err) = do_ws(
        &["--stamp", bin.to_str().unwrap()],
        &[("ALSEM_DO_WS_ROOT", root_s)],
    );
    assert_eq!(code, Some(0), "{err}");
    let sum =
        String::from_utf8(Command::new("sha256sum").arg(&bin).output().unwrap().stdout).unwrap();
    assert_eq!(
        out,
        format!(
            "do={commit} alsem=al-sem_9.9.9 alsem_sha256={}\n",
            &sum[..16]
        )
    );
    // A rebuilt binary with the same version stamps differently.
    std::fs::write(&bin, "#!/bin/sh\necho 'al-sem 9.9.9'\n# rebuilt\n").unwrap();
    let (_, out2, _) = do_ws(
        &["--stamp", bin.to_str().unwrap()],
        &[("ALSEM_DO_WS_ROOT", root_s)],
    );
    assert_ne!(out, out2, "two builds, one stamp");

    // Several: refused, never a guess.
    checkout(&root, "bbbb2222");
    let (code, out, err) = do_ws(&[], &[("ALSEM_DO_WS_ROOT", root_s)]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("several live DO checkouts"), "{err}");

    // DO_WS wins over the search; a folder that is no AL workspace is refused.
    let (code, out, err) = do_ws(
        &[],
        &[
            ("ALSEM_DO_WS_ROOT", root_s),
            ("DO_WS", ws.to_str().unwrap()),
        ],
    );
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, format!("{}\n", ws.display()));
    let (code, _, err) = do_ws(&[], &[("DO_WS", t.path().to_str().unwrap())]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("is not an AL workspace"), "{err}");
}

/// No gate reads the live workspace: only do-ws itself and switch-baseline (the engine-switch
/// harness, no gate) name it in code (a comment naming it, as gate-env's, runs nothing).
#[test]
fn no_gate_reads_the_live_do_workspace() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let mut readers: Vec<String> = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if !p.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        if text
            .lines()
            .any(|l| !l.trim_start().starts_with('#') && l.contains("do-ws"))
        {
            readers.push(p.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    readers.sort();
    assert_eq!(readers, ["do-ws", "switch-baseline"]);
}
