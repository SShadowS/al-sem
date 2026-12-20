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
    let mut c = crate::clean_env::command(script());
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

/// A DO checkout `<root>/DO-<name>/Cloud`, shaped as DO is: the git repo is `DO-<name>`,
/// the workspace (app.json) its `Cloud/`. Its commit.
fn checkout(root: &Path, name: &str) -> String {
    let top = root.join(format!("DO-{name}"));
    let ws = top.join("Cloud");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("app.json"), "{}\n").unwrap();
    std::fs::write(top.join(".gitignore"), ".alpackages/\n").unwrap();
    crate::git::run(&top, &["init", "-q", "-b", "master"]);
    crate::git::run(&top, &["config", "user.name", "t"]);
    crate::git::run(&top, &["config", "user.email", "t@example.invalid"]);
    crate::git::run(&top, &["add", "."]);
    crate::git::run(&top, &["commit", "-qm", "c"]);
    String::from_utf8_lossy(&crate::git::run(&top, &["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string()
}

/// The packages field of a workspace with no `.app` (sha256 of empty input, 16 hex).
const EMPTY: &str = "e3b0c44298fc1c14";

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
            "do={commit} dirty=0 packages={EMPTY} alsem=al-sem_9.9.9 alsem_sha256={}\n",
            &sum[..16]
        )
    );
    let stamp = || {
        let (code, out, err) = do_ws(
            &["--stamp", bin.to_str().unwrap()],
            &[("ALSEM_DO_WS_ROOT", root_s)],
        );
        assert_eq!(code, Some(0), "{err}");
        out
    };
    // The gitignored packages: a package added moves the stamp, and only its packages field.
    std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
    std::fs::write(ws.join(".alpackages/a.app"), "one").unwrap();
    let with_pkg = stamp();
    assert!(!with_pkg.contains(EMPTY), "{with_pkg}");
    let pkg_field = with_pkg.split(' ').nth(2).unwrap();
    assert_eq!(
        with_pkg.replace(pkg_field, &format!("packages={EMPTY}")),
        out
    );
    std::fs::write(ws.join(".alpackages/a.app"), "two").unwrap();
    assert_ne!(stamp(), with_pkg, "a package's bytes");
    std::fs::remove_dir_all(ws.join(".alpackages")).unwrap();
    // The checkout top's packages count too (the loader reads ancestors up to the git top).
    let top = root.join("DO-aaaa1111");
    std::fs::create_dir_all(top.join(".alpackages")).unwrap();
    std::fs::write(top.join(".alpackages/b.app"), "one").unwrap();
    assert_ne!(stamp(), out, "the top's packages");
    std::fs::remove_dir_all(top.join(".alpackages")).unwrap();
    // A tracked edit moves dirty= (same commit), and two edits of one file stamp apart.
    std::fs::write(ws.join("app.json"), "{\"x\": 1}\n").unwrap();
    let edit1 = stamp();
    std::fs::write(ws.join("app.json"), "{\"x\": 2}\n").unwrap();
    let edit2 = stamp();
    for e in [&edit1, &edit2] {
        assert!(!e.contains("dirty=0"), "{e}");
        assert!(e.starts_with(&format!("do={commit} dirty=")), "{e}");
    }
    assert_ne!(edit1, edit2, "two edits, one stamp");
    std::fs::write(ws.join("app.json"), "{}\n").unwrap();
    assert_eq!(stamp(), out);
    // A rebuilt binary with the same version stamps differently.
    std::fs::write(&bin, "#!/bin/sh\necho 'al-sem 9.9.9'\n# rebuilt\n").unwrap();
    let (code, out2, err) = do_ws(
        &["--stamp", bin.to_str().unwrap()],
        &[("ALSEM_DO_WS_ROOT", root_s)],
    );
    assert_eq!(code, Some(0), "{err}");
    let sum2 =
        String::from_utf8(Command::new("sha256sum").arg(&bin).output().unwrap().stdout).unwrap();
    assert_ne!(sum, sum2);
    assert_eq!(
        out2,
        format!(
            "do={commit} dirty=0 packages={EMPTY} alsem=al-sem_9.9.9 alsem_sha256={}\n",
            &sum2[..16]
        ),
        "two builds, one stamp"
    );

    // A workspace folder copied into some other repository: its commit is not DO's.
    let other = t.path().join("other");
    let inner = other.join("deep/DO-cccc3333/Cloud");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("app.json"), "{}\n").unwrap();
    crate::git::run(&other, &["init", "-q", "-b", "master"]);
    let (code, out3, err) = do_ws(
        &["--stamp", bin.to_str().unwrap()],
        &[("DO_WS", inner.to_str().unwrap())],
    );
    assert_eq!((code, out3.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("is not the top"), "{err}");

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
    // A bare DO_WS (not CDO_WS or ENFORCE_CDO_WS) on a code line.
    let bare = |l: &str| {
        l.match_indices("DO_WS").any(|(i, _)| {
            !l[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let (mut runs, mut reads): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    // Every file under scripts/, nested helpers (claude-hooks/, git-hooks/, ...) included.
    let mut todo = vec![dir.clone()];
    let mut files = Vec::new();
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                todo.push(p);
            } else if p.is_file() {
                files.push(p);
            }
        }
    }
    assert!(
        files
            .iter()
            .any(|p| p.ends_with("claude-hooks/cdo-slot-guard"))
    );
    for p in files {
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let name = p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned();
        let code = || text.lines().filter(|l| !l.trim_start().starts_with('#'));
        if code().any(|l| l.contains("do-ws")) {
            runs.push(name.clone());
        }
        if code().any(bare) {
            reads.push(name);
        }
    }
    runs.sort();
    reads.sort();
    assert_eq!(runs, ["do-ws", "switch-baseline"]);
    // gate-env lists the name (it reads nothing); cdo-gate names it to REFUSE it in a pass
    // record's environment; privacy-scan (TLS-412) adds the live checkout to the private source
    // it refuses to see copied into a push: more refusals, never a verdict that moves with it.
    assert_eq!(
        reads,
        [
            "cdo-gate",
            "do-ws",
            "gate-env",
            "privacy-scan",
            "switch-baseline"
        ]
    );
}
