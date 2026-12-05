//! ⟨TLS-229⟩ `scripts/prune-worktrees`: remove finished worktrees, reclaim a
//! landed one's `target/`. Every test runs the script on a throwaway repository
//! with its own worktrees and a fake coord task folder (`--repo`, `--coord`),
//! never on the real /work/alsem-wt. (tests/tooling/ does not exist on master;
//! the land tests live here in tests/cli/.)
use crate::clean_env::clean_env;
use crate::git;
use std::path::{Path, PathBuf};

const PRUNE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/prune-worktrees");

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    main: PathBuf,
    coord: PathBuf,
    live: std::process::Child,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.live.kill();
        let _ = self.live.wait();
    }
}

impl Fixture {
    fn wt(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    /// `scripts/prune-worktrees --repo <main> --coord <coord> <args>`; (exit, output).
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(PRUNE)
            .arg("--repo")
            .arg(&self.main)
            .arg("--coord")
            .arg(&self.coord);
        clean_env(&mut cmd);
        let out = cmd.args(args).output().expect("run prune-worktrees");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (
            out.status.code(),
            text.replace(self.root.to_str().unwrap(), ""),
        )
    }
    /// A worktree `<root>/<name>` on a new branch `branch` with one commit and a
    /// 2 MiB `target/` (`branch` None: detached on master). `merge`: merged
    /// into master. `state`: the coord state file written for each task id.
    fn add(&self, name: &str, branch: Option<&str>, merge: bool) {
        let path = self.wt(name);
        let p = path.to_str().unwrap();
        match branch {
            Some(b) => {
                git::run(&self.main, &["switch", "-qc", b, "master"]);
                std::fs::write(self.main.join(format!("{name}.txt")), name).unwrap();
                git::run(&self.main, &["add", "-A"]);
                git::run(&self.main, &["commit", "-qm", name]);
                git::run(&self.main, &["switch", "-q", "master"]);
                if merge {
                    git::run(&self.main, &["merge", "-q", "--no-ff", "--no-edit", b]);
                }
                git::run(&self.main, &["worktree", "add", "-q", p, b]);
            }
            None => {
                git::run(
                    &self.main,
                    &["worktree", "add", "-q", "--detach", p, "master"],
                );
            }
        }
        std::fs::create_dir_all(path.join("target/debug")).unwrap();
        std::fs::write(path.join("target/debug/big"), vec![1u8; 2 << 20]).unwrap();
    }
    fn task(&self, id: &str, state: Option<&str>) {
        let d = self.coord.join(id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("task.md"), "x").unwrap();
        if let Some(s) = state {
            std::fs::write(d.join(format!("{s}.json")), "{}").unwrap();
        }
    }
}

fn exists(p: &Path) -> bool {
    p.exists()
}

/// Worktrees, one per guard: `acc` (accepted) and `drop` (dropped) are the
/// only finished, merged, clean, idle ones; the rest each fail one check.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let main = root.join("main");
    let coord = root.join("coord");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::create_dir_all(&coord).unwrap();
    git::run(&main, &["init", "-q", "-b", "master"]);
    std::fs::write(main.join("a.txt"), "base\n").unwrap();
    // target/ is build output, ignored as in the real repo.
    std::fs::write(main.join(".gitignore"), "/target\n").unwrap();
    git::run(&main, &["add", "-A"]);
    git::run(&main, &["commit", "-qm", "base"]);
    let mut f = Fixture {
        _dir: dir,
        root: root.clone(),
        main,
        coord,
        live: std::process::Command::new("true").spawn().unwrap(),
    };
    f.add("acc", Some("tools/tls-1-done"), true);
    f.task("TLS-1", Some("accepted"));
    f.add("drop", Some("alsem/eng-2-gone"), true);
    f.task("ENG-2", Some("dropped"));
    f.add("open", Some("tools/tls-3-doing"), true);
    f.task("TLS-3", None);
    f.add("unmerged", Some("tools/tls-4-wip"), false);
    f.task("TLS-4", Some("accepted"));
    f.add("noid", Some("chore/readme"), true);
    f.add("detached", None, false);
    f.add("dirty", Some("tools/tls-5-dirty"), true);
    f.task("TLS-5", Some("accepted"));
    std::fs::write(f.wt("dirty").join("new.txt"), "x").unwrap();
    f.add("live", Some("tools/tls-6-live"), true);
    f.task("TLS-6", Some("accepted"));
    f.add("prot", Some("tools/tls-7-prot"), true);
    f.task("TLS-7", Some("accepted"));
    f.add("multi", Some("tools/tls-8-9-pair"), true);
    f.task("TLS-8", Some("accepted"));
    f.live = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(f.wt("live"))
        .spawn()
        .unwrap();
    f
}

/// The dry run lists exactly the finished worktrees, with their size, says why
/// it skips each other one, and changes nothing.
///
/// Proofs (2026-12-05, each break with Edit, reverted): see
/// /work/.al-sem/tools-notes/tls229/proofs.md (one per guard: protected,
/// dropped, open task, unmerged, dirty, live).
#[test]
fn prune_lists_only_finished_merged_clean_idle_worktrees() {
    let f = fixture();
    let prot = f.wt("prot");
    let (code, text) = f.run(&["--protect", prot.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("DRY RUN"), "{text}");
    assert!(text.contains("/work/bench"), "always protected: {text}");
    assert!(
        text.contains("merged into: master"),
        "no origin: master: {text}"
    );
    for line in [
        "remove  /acc (tools/tls-1-done): ",
        "remove  /drop (alsem/eng-2-gone): ",
        "skip    /main: the main checkout",
        "skip    /open: task not accepted or dropped: TLS-3 open",
        "skip    /unmerged: tools/tls-4-wip not merged into master",
        "skip    /noid: no coord task id in branch chore/readme",
        "skip    /detached: detached HEAD",
        "skip    /dirty: uncommitted changes",
        "skip    /live: a live process is inside",
        "skip    /prot: protected (/prot)",
        "skip    /multi: no coord task TLS-9 (branch tools/tls-8-9-pair)",
        "prune-worktrees: 2 would be removed, ",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(text.contains("tls-1-done): 2 MiB"), "its size: {text}");
    for wt in ["acc", "drop"] {
        assert!(
            exists(&f.wt(wt).join("target")),
            "a dry run removes nothing"
        );
    }
}

/// `--apply` removes the two finished worktrees (source, target/ and all) and
/// no other; branches stay.
#[test]
fn prune_apply_removes_only_the_candidates() {
    let f = fixture();
    let prot = f.wt("prot");
    let (code, text) = f.run(&["--apply", "--protect", prot.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("prune-worktrees: 2 will be removed"),
        "{text}"
    );
    assert!(!exists(&f.wt("acc")) && !exists(&f.wt("drop")), "{text}");
    for wt in [
        "open", "unmerged", "noid", "detached", "dirty", "live", "prot", "multi",
    ] {
        assert!(
            exists(&f.wt(wt).join("target/debug/big")),
            "{wt} kept: {text}"
        );
    }
    let list = String::from_utf8(git::run(&f.main, &["worktree", "list"]).stdout).unwrap();
    assert!(
        !list.contains("/acc ") && !list.contains("/drop "),
        "{list}"
    );
    git::run(&f.main, &["rev-parse", "--verify", "tools/tls-1-done"]);
    git::run(&f.main, &["rev-parse", "--verify", "alsem/eng-2-gone"]);
}

/// `--reclaim-targets` deletes only `target/` of a merged, idle worktree on a
/// branch given (sources stay); an unmerged one and a live one keep theirs;
/// without `--apply` nothing is deleted. No coord check: land runs it before
/// the task is accepted.
#[test]
fn reclaim_targets_deletes_only_target() {
    let f = fixture();
    let branches = ["tools/tls-3-doing", "tools/tls-4-wip", "tools/tls-6-live"];
    let mut args = vec!["--reclaim-targets"];
    args.extend(branches);
    let (code, text) = f.run(&args);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("1 would be reclaimed"), "{text}");
    assert!(exists(&f.wt("open").join("target")), "dry run: {text}");

    args.push("--apply");
    let (code, text) = f.run(&args);
    assert_eq!(code, Some(0), "{text}");
    for line in [
        "reclaim /open/target (tools/tls-3-doing): 2 MiB",
        "skip    /unmerged: not merged into master",
        "skip    /live: a live process is inside",
        "done    /open/target: 2 MiB freed",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!exists(&f.wt("open").join("target")), "{text}");
    assert!(exists(&f.wt("open").join("open.txt")), "source kept");
    assert!(exists(&f.wt("unmerged").join("target/debug/big")));
    assert!(exists(&f.wt("live").join("target/debug/big")));
    assert!(
        exists(&f.wt("acc").join("target/debug/big")),
        "a branch not given"
    );
}
