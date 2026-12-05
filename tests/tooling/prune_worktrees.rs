//! ⟨TLS-229⟩ `scripts/prune-worktrees`: remove finished worktrees, reclaim a
//! landed one's `target/`. Every test runs the script on a throwaway repository
//! with its own worktrees and a fake coord task folder (`--repo`, `--coord`),
//! never on the real /work/alsem-wt. (tests/tooling/ does not exist on master;
//! the land tests live here in tests/cli/.)
//!
//! Proofs: /work/.al-sem/tools-notes/tls229/proofs.md (one per guard).
use crate::clean_env::clean_env;
use crate::git;
use std::os::unix::fs::PermissionsExt;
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
    /// `scripts/prune-worktrees --repo <main> --coord <coord> <args>` with extra
    /// environment `env`; (exit, output with the temporary root cut out).
    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(PRUNE)
            .arg("--repo")
            .arg(&self.main)
            .arg("--coord")
            .arg(&self.coord);
        clean_env(&mut cmd);
        for (k, v) in env {
            cmd.env(k, v);
        }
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
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        self.run_env(args, &[])
    }
    /// A new branch `branch` from master with one commit writing `<name>.txt`
    /// (and the `forced` paths, added past .gitignore); merged into master when
    /// `merge`.
    fn branch(&self, name: &str, branch: &str, merge: bool, forced: &[&str]) {
        git::run(&self.main, &["switch", "-qc", branch, "master"]);
        std::fs::write(self.main.join(format!("{name}.txt")), name).unwrap();
        git::run(&self.main, &["add", "-A"]);
        for f in forced {
            let p = self.main.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "tracked").unwrap();
            git::run(&self.main, &["add", "-f", f]);
        }
        git::run(&self.main, &["commit", "-qm", name]);
        git::run(&self.main, &["switch", "-q", "master"]);
        if merge {
            git::run(&self.main, &["merge", "-q", "--no-ff", "--no-edit", branch]);
        }
    }
    /// A worktree `<root>/<name>` on a new branch (`branch` None: detached on
    /// master), with a 2 MiB `target/`.
    fn add(&self, name: &str, branch: Option<&str>, merge: bool) {
        let p = self.wt(name);
        match branch {
            Some(b) => {
                self.branch(name, b, merge, &[]);
                git::run(
                    &self.main,
                    &["worktree", "add", "-q", p.to_str().unwrap(), b],
                );
            }
            None => {
                git::run(
                    &self.main,
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "--detach",
                        p.to_str().unwrap(),
                        "master",
                    ],
                );
            }
        }
        write(&p.join("target/debug/big"), &vec![1u8; 2 << 20]);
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

fn write(p: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn exists(p: &Path) -> bool {
    p.exists()
}

/// Worktrees, one per guard: `acc` (accepted; it also holds target2/ and a
/// `__pycache__/`, known build output) and `drop` (dropped) are the only
/// finished, merged, clean, idle ones; each other one fails one check.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let main = root.join("main");
    let coord = root.join("coord");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::create_dir_all(&coord).unwrap();
    git::run(&main, &["init", "-q", "-b", "master"]);
    std::fs::write(main.join("a.txt"), "base\n").unwrap();
    // As the real repo: build output, a grammar clone and agent notes ignored.
    std::fs::write(
        main.join(".gitignore"),
        "/target\n/target2/\n/tree-sitter-al/\n.agent/\n__pycache__/\n",
    )
    .unwrap();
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
    write(&f.wt("acc").join("target2/x"), b"x");
    write(&f.wt("acc").join("scripts/__pycache__/m.pyc"), b"x");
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
    f.add("locked", Some("tools/tls-10-locked"), true);
    f.task("TLS-10", Some("accepted"));
    git::run(
        &f.main,
        &["worktree", "lock", f.wt("locked").to_str().unwrap()],
    );
    f.add("ign", Some("tools/tls-11-ign"), true);
    f.task("TLS-11", Some("accepted"));
    write(&f.wt("ign").join(".agent/notes.md"), b"evidence");
    write(&f.wt("ign").join("tree-sitter-al/grammar.js"), b"x");
    f.add("mixed", Some("tools/tls-12-eng-13-fix"), true);
    f.task("TLS-12", Some("accepted"));
    f.task("ENG-13", Some("accepted"));
    f.live = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(f.wt("live"))
        .spawn()
        .unwrap();
    f
}

const KEPT: [&str; 11] = [
    "open", "unmerged", "noid", "detached", "dirty", "live", "prot", "multi", "locked", "ign",
    "mixed",
];

/// The dry run lists exactly the finished worktrees, with their size, says why
/// it skips each other one, and changes nothing.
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
        "skip    /noid: no clear coord task id in branch chore/readme",
        "skip    /detached: detached HEAD",
        "skip    /dirty: uncommitted changes",
        "skip    /live: a live process is inside",
        "skip    /prot: protected (/prot)",
        "skip    /multi: no coord task TLS-9 (branch tools/tls-8-9-pair)",
        "skip    /locked: locked worktree",
        "skip    /ign: ignored files that are not build output: .agent/, tree-sitter-al/",
        "skip    /mixed: no clear coord task id in branch tools/tls-12-eng-13-fix",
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
/// no other; branches stay. `--allow-ignored` lets the one with only ignored
/// notes through.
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
    for wt in KEPT {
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

    let (code, text) = f.run(&["--allow-ignored", "--protect", prot.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("remove  /ign (tools/tls-11-ign): "), "{text}");
}

/// With `--apply` every candidate is checked again right before its removal:
/// a task reopened (accepted.json gone) or a worktree locked after the listing
/// keeps it.
#[test]
fn prune_apply_rechecks_everything() {
    let f = fixture();
    let hook = format!(
        "rm '{}' && git -C '{}' worktree lock '{}'",
        f.coord.join("TLS-1/accepted.json").display(),
        f.main.display(),
        f.wt("drop").display()
    );
    let prot = f.wt("prot");
    let (code, text) = f.run_env(
        &["--apply", "--protect", prot.to_str().unwrap()],
        &[("PRUNE_WORKTREES_TEST_AFTER_LIST", &hook)],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("prune-worktrees: 2 will be removed"),
        "{text}"
    );
    for line in [
        "skip    /acc: task not accepted or dropped: TLS-1 open (re-check)",
        "skip    /drop: locked worktree (re-check)",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(exists(&f.wt("acc").join("target")) && exists(&f.wt("drop").join("target")));
}

/// A worktree whose folder was swapped for a symlink (to the moved real tree)
/// is skipped by both modes: nothing behind the link is deleted.
#[test]
fn a_symlinked_worktree_path_is_skipped() {
    let f = fixture();
    let real = f.wt("acc-real");
    std::fs::rename(f.wt("acc"), &real).unwrap();
    std::os::unix::fs::symlink(&real, f.wt("acc")).unwrap();
    let (code, text) = f.run(&["--apply"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("skip    /acc: its path has a symlink (real path /acc-real)"),
        "{text}"
    );
    let (code, text) = f.run(&["--apply", "--reclaim-targets", "tools/tls-1-done"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("skip    /acc: its path has a symlink"),
        "{text}"
    );
    assert!(exists(&real.join("target/debug/big")), "{text}");
}

/// `--reclaim-targets` deletes only `target/` of a merged, idle worktree on a
/// branch given (sources stay); an unmerged one, a live one, a symlinked
/// target/ and a target/ holding tracked files keep theirs; without `--apply`
/// nothing is deleted. No coord check: land runs it before the task is accepted.
#[test]
fn reclaim_targets_deletes_only_target() {
    let f = fixture();
    let shared = f.root.join("shared");
    write(&shared.join("keep"), b"x");
    std::fs::remove_dir_all(f.wt("drop").join("target")).unwrap();
    std::os::unix::fs::symlink(&shared, f.wt("drop").join("target")).unwrap();
    // A branch whose .gitignore no longer ignores target/: git sees it as new
    // work. Made before `tracked`, whose merge puts target/keep.txt into master.
    f.branch("untr", "tools/tls-15-untr", true, &[".gitignore"]);
    let untr = f.wt("untr");
    git::run(
        &f.main,
        &[
            "worktree",
            "add",
            "-q",
            untr.to_str().unwrap(),
            "tools/tls-15-untr",
        ],
    );
    write(&untr.join("target/notes.md"), b"x");
    f.branch(
        "tracked",
        "tools/tls-14-tracked",
        true,
        &["target/keep.txt"],
    );
    let tracked = f.wt("tracked");
    git::run(
        &f.main,
        &[
            "worktree",
            "add",
            "-q",
            tracked.to_str().unwrap(),
            "tools/tls-14-tracked",
        ],
    );

    let mut args = vec![
        "--reclaim-targets",
        "tools/tls-15-untr",
        "tools/tls-3-doing",
        "tools/tls-4-wip",
        "tools/tls-6-live",
        "alsem/eng-2-gone",
        "tools/tls-14-tracked",
    ];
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
        "skip    /drop: target/ is a symlink or no folder: kept",
        "skip    /tracked: files under target/ are tracked in git",
        "skip    /untr: changes under target/ in git",
        "done    /open/target: 2 MiB freed",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!exists(&f.wt("open").join("target")), "{text}");
    assert!(exists(&f.wt("open").join("open.txt")), "source kept");
    assert!(exists(&f.wt("unmerged").join("target/debug/big")));
    assert!(exists(&f.wt("live").join("target/debug/big")));
    assert!(exists(&shared.join("keep")) && f.wt("drop").join("target").is_symlink());
    assert!(exists(&tracked.join("target/keep.txt")));
    assert!(exists(&untr.join("target/notes.md")));
    assert!(
        exists(&f.wt("acc").join("target/debug/big")),
        "a branch not given"
    );
}

/// With `--apply`, a process whose /proc it cannot read (pid 1, init, aside)
/// makes the run refuse and change nothing; a dry run names it. A stand-in
/// /proc (`PRUNE_WORKTREES_TEST_PROC`) holds unreadable pid folders.
#[test]
fn an_unreadable_process_refuses_apply() {
    let f = fixture();
    let proc = f.root.join("proc");
    // pid 1: nothing readable. pid 77: cwd and root readable, its fd list not.
    std::fs::create_dir_all(proc.join("1")).unwrap();
    std::fs::set_permissions(proc.join("1"), std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::create_dir_all(proc.join("77/fd")).unwrap();
    std::os::unix::fs::symlink("/", proc.join("77/cwd")).unwrap();
    std::os::unix::fs::symlink("/", proc.join("77/root")).unwrap();
    std::fs::set_permissions(proc.join("77/fd"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let proc_s = proc.to_str().unwrap().to_string();
    let env = [("PRUNE_WORKTREES_TEST_PROC", proc_s.as_str())];
    let args = ["--reclaim-targets", "tools/tls-3-doing"];
    let (code, text) = f.run_env(&args, &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("cannot read /proc of pids "), "{text}");
    assert!(text.contains("with --apply this run refuses"), "{text}");

    let (code, text) = f.run_env(&["--apply", args[0], args[1]], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("REFUSED"), "{text}");
    assert!(exists(&f.wt("open").join("target/debug/big")), "{text}");

    // pid 1 alone is allowed.
    std::fs::set_permissions(proc.join("77/fd"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(proc.join("77")).unwrap();
    let (code, text) = f.run_env(&["--apply", args[0], args[1]], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(!exists(&f.wt("open").join("target")), "{text}");
}
