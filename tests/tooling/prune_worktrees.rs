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
    /// Hermetic: without a stand-in /proc it reads only the fixture's own
    /// process (`PRUNE_WORKTREES_TEST_PIDS`), never the host's others, which
    /// may be exiting (one caught mid-exit made an apply refuse).
    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(PRUNE)
            .arg("--repo")
            .arg(&self.main)
            .arg("--coord")
            .arg(&self.coord);
        clean_env(&mut cmd);
        if !env.iter().any(|(k, _)| *k == "PRUNE_WORKTREES_TEST_PROC") {
            cmd.env("PRUNE_WORKTREES_TEST_PIDS", self.live.id().to_string());
        }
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
        // ⟨TLS-308⟩ A cargo profile's shape: reclaim resets profiles only.
        write(&p.join("target/debug/.fingerprint/dep-1/dep"), b"x");
        write(&p.join("target/debug/.cargo-lock"), b"");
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

const KEPT: [&str; 10] = [
    "open", "unmerged", "noid", "detached", "dirty", "live", "prot", "multi", "locked", "mixed",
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
        "reclaim /ign/target (tools/tls-11-ign): 2 MiB (notes kept: .agent/, tree-sitter-al/)",
        "skip    /mixed: no clear coord task id in branch tools/tls-12-eng-13-fix",
        "prune-worktrees: 2 would be removed, 1 target/ would be reclaimed, ",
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

/// ⟨TLS-255⟩ The task kind in a branch is read in any case: lane-engine2 names
/// its branches `eng/ENG-<n>`, and those landed worktrees were never pruned.
#[test]
fn an_uppercase_task_branch_is_read() {
    let f = fixture();
    f.add("upper", Some("eng/ENG-14"), true);
    f.task("ENG-14", Some("accepted"));
    f.add("mixcase", Some("Eng/eng-15-fix"), true);
    f.task("ENG-15", Some("accepted"));
    f.add("upmixed", Some("eng/ENG-16-TLS-17"), true);
    f.task("ENG-16", Some("accepted"));
    // sol r1: only ASCII folds; `ſ` (U+017F) is no `s`, so this is not TLS-1
    // (accepted in the fixture).
    f.add("longs", Some("tools/tl\u{17f}-1"), true);
    let (code, text) = f.run(&[]);
    assert_eq!(code, Some(0), "{text}");
    for line in [
        "remove  /upper (eng/ENG-14): ",
        "remove  /mixcase (Eng/eng-15-fix): ",
        "skip    /upmixed: no clear coord task id in branch eng/ENG-16-TLS-17",
        "skip    /longs: no clear coord task id in branch tools/tl\u{17f}-1",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

/// ⟨TLS-268⟩ A digit of another script after the id may be a second id the
/// script cannot read (`tls-14-١٥`: TLS-14 and TLS-١٥, Arabic-Indic digits),
/// so the branch is unclear and `--apply` keeps it although TLS-14 is accepted.
/// With TLS-255's `(?a)` narrowing `\d` it read as TLS-14 alone and was removed.
#[test]
fn a_non_ascii_digit_after_the_id_keeps_the_worktree() {
    let f = fixture();
    f.add("arabic", Some("tools/tls-14-\u{661}\u{665}-pair"), true);
    f.task("TLS-14", Some("accepted"));
    let (code, text) = f.run(&["--apply"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(
            "skip    /arabic: no clear coord task id in branch tools/tls-14-\u{661}\u{665}-pair"
        ),
        "{text}"
    );
    assert!(exists(&f.wt("arabic").join("target/debug/big")), "{text}");
}

/// `--apply` removes the two finished worktrees (source, target/ and all) and
/// no other; branches stay. The finished one holding notes (`ign`) keeps its
/// worktree and notes and loses only its target/. `--allow-ignored` would
/// remove it whole.
#[test]
fn prune_apply_removes_only_the_candidates() {
    let f = fixture();
    let prot = f.wt("prot");
    let (code, text) = f.run(&["--apply", "--protect", prot.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("prune-worktrees: 2 will be removed, 1 target/ will be reclaimed"),
        "{text}"
    );
    assert!(!exists(&f.wt("acc")) && !exists(&f.wt("drop")), "{text}");
    // ⟨TLS-308⟩ Its build output goes, target/ itself stays (target_heal's reclaim).
    assert!(!exists(&f.wt("ign").join("target/debug/big")), "{text}");
    assert!(exists(&f.wt("ign").join(".agent/notes.md")) && exists(&f.wt("ign").join("ign.txt")));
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
/// keeps it, and so does one whose verdict changed (`ign`'s notes deleted: it
/// would now be removed whole, not reclaimed).
#[test]
fn prune_apply_rechecks_everything() {
    let f = fixture();
    let hook = format!(
        "rm '{}' && git -C '{}' worktree lock '{}' && rm -r '{}' '{}'",
        f.coord.join("TLS-1/accepted.json").display(),
        f.main.display(),
        f.wt("drop").display(),
        f.wt("ign").join(".agent").display(),
        f.wt("ign").join("tree-sitter-al").display()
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
        "skip    /ign: its verdict changed (reclaim -> remove) (re-check)",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    for wt in ["acc", "drop", "ign"] {
        assert!(exists(&f.wt(wt).join("target")), "{wt}: {text}");
    }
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
    // A git repository inside target/ (a dependency checkout, say): never build
    // output. Made first: the merges below change master's .gitignore.
    f.add("nested", Some("tools/tls-16-nested"), true);
    f.task("TLS-16", Some("accepted"));
    write(&f.wt("nested").join("target/dep/.git/HEAD"), b"ref: x\n");
    // A finished worktree with notes whose target/ is a symlink: its target/
    // goes through reclaim's guards, so nothing is reclaimed.
    f.add("ignsym", Some("tools/tls-17-ignsym"), true);
    f.task("TLS-17", Some("accepted"));
    write(&f.wt("ignsym").join(".agent/n.md"), b"x");
    std::fs::remove_dir_all(f.wt("ignsym").join("target")).unwrap();
    std::os::unix::fs::symlink(&shared, f.wt("ignsym").join("target")).unwrap();
    // A repository inside an ignored cache folder the removal would delete.
    f.add("cache", Some("tools/tls-18-cache"), true);
    f.task("TLS-18", Some("accepted"));
    write(
        &f.wt("cache").join("scripts/__pycache__/dep/.git/HEAD"),
        b"ref: x\n",
    );
    // A bare repository (HEAD, objects/, refs/; no `.git`) inside target/.
    f.add("bare", Some("tools/tls-19-bare"), true);
    f.task("TLS-19", Some("accepted"));
    let bare = f.wt("bare").join("target/dep.git");
    write(&bare.join("HEAD"), b"ref: refs/heads/main\n");
    std::fs::create_dir_all(bare.join("objects")).unwrap();
    std::fs::create_dir_all(bare.join("refs")).unwrap();
    // A protected folder inside a worktree: it holds what a removal would delete.
    let keep = f.wt("acc").join("keep");
    std::fs::create_dir_all(&keep).unwrap();
    let (code, text) = f.run(&["--protect", keep.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{text}");
    for line in [
        "skip    /acc: holds a protected folder (/acc/keep)",
        "skip    /cache: build output holds a git repository: scripts/__pycache__/dep/.git",
        "skip    /bare: build output holds a git repository: target/dep.git (a bare repository)",
        "skip    /nested: build output holds a git repository: target/dep/.git",
        // A symlinked target is listed as the ignored file `target`, not the folder `target/`.
        "skip    /ignsym: ignored files that are not build output (.agent/, target), and its target/ is not \
         reclaimed: target/ is a symlink or no folder: kept",
    ] {
        assert!(text.contains(line), "prune: {line}: {text}");
    }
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
        "tools/tls-16-nested",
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
    // A protected folder inside target/ keeps the whole target/.
    let keep = f.wt("open").join("target/keep");
    std::fs::create_dir_all(&keep).unwrap();
    let mut protected = args.clone();
    protected.extend(["--apply", "--protect", keep.to_str().unwrap()]);
    let (code, text) = f.run(&protected);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("skip    /open: holds a protected folder (/open/target/keep)"),
        "{text}"
    );
    assert!(exists(&keep), "{text}");
    std::fs::remove_dir(&keep).unwrap();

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
        "skip    /nested: target/ holds a git repository: target/dep/.git",
        "done    /open/target: 2 MiB freed",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    // The profile's build output goes; the folder and cargo's lock files stay.
    assert!(!exists(&f.wt("open").join("target/debug/big")), "{text}");
    assert!(
        exists(&f.wt("open").join("target/debug/.cargo-lock")),
        "{text}"
    );
    assert!(exists(&f.wt("open").join("open.txt")), "source kept");
    assert!(exists(&f.wt("unmerged").join("target/debug/big")));
    assert!(exists(&f.wt("live").join("target/debug/big")));
    assert!(exists(&shared.join("keep")) && f.wt("drop").join("target").is_symlink());
    assert!(exists(&tracked.join("target/keep.txt")));
    assert!(exists(&untr.join("target/notes.md")));
    assert!(exists(&f.wt("nested").join("target/dep/.git/HEAD")));
    assert!(
        exists(&f.wt("acc").join("target/debug/big")),
        "a branch not given"
    );
}

/// One thread `<proc>/<pid>/task/<tid>` of a stand-in /proc: its state (`S`,
/// `Z` for a zombie, `X` for dead), and its cwd (None: missing). root and exe point at
/// `/`, the fd list and maps are empty.
fn fake_thread(proc: &Path, pid: &str, tid: &str, state: &str, cwd: Option<&Path>) {
    let t = proc.join(pid).join("task").join(tid);
    std::fs::create_dir_all(t.join("fd")).unwrap();
    std::fs::write(t.join("status"), format!("Name:\tx\nState:\t{state} (x)\n")).unwrap();
    std::fs::write(t.join("maps"), "").unwrap();
    std::os::unix::fs::symlink("/", t.join("root")).unwrap();
    std::os::unix::fs::symlink("/", t.join("exe")).unwrap();
    if let Some(c) = cwd {
        std::os::unix::fs::symlink(c, t.join("cwd")).unwrap();
    }
}

/// With `--apply`, a process whose /proc it cannot read makes the run refuse
/// and change nothing; a dry run names it, under a `TEST HOOK:` header. pid 1
/// (the container's init) is the one exemption. The stand-in /proc
/// (`PRUNE_WORKTREES_TEST_PROC`) holds: pid 1 unreadable; pid 77 with its fd
/// list unreadable; then pid 99 whose thread has no cwd while the pid exists.
#[test]
fn an_unreadable_process_refuses_apply() {
    let f = fixture();
    let proc = f.root.join("proc");
    std::fs::create_dir_all(proc.join("1")).unwrap();
    std::fs::set_permissions(proc.join("1"), std::fs::Permissions::from_mode(0o000)).unwrap();
    fake_thread(&proc, "77", "77", "S", Some(Path::new("/")));
    let fd77 = proc.join("77/task/77/fd");
    std::fs::set_permissions(&fd77, std::fs::Permissions::from_mode(0o000)).unwrap();
    let proc_s = proc.to_str().unwrap().to_string();
    let env = [("PRUNE_WORKTREES_TEST_PROC", proc_s.as_str())];
    let args = ["--reclaim-targets", "tools/tls-3-doing"];
    let (code, text) = f.run_env(&args, &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("TEST HOOK: PRUNE_WORKTREES_TEST_PROC="),
        "{text}"
    );
    assert!(text.contains("cannot read /proc of pids "), "{text}");
    assert!(text.contains("with --apply this run refuses"), "{text}");

    let (code, text) = f.run_env(&["--apply", args[0], args[1]], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("REFUSED"), "{text}");
    assert!(exists(&f.wt("open").join("target/debug/big")), "{text}");

    // A thread with no cwd while its pid exists: unreadable, not "gone".
    std::fs::set_permissions(&fd77, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(proc.join("77")).unwrap();
    fake_thread(&proc, "99", "99", "S", None);
    let (code, text) = f.run_env(&["--apply", args[0], args[1]], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("REFUSED"), "{text}");
    assert!(exists(&f.wt("open").join("target/debug/big")), "{text}");

    // pid 1 alone is allowed.
    std::fs::remove_dir_all(proc.join("99")).unwrap();
    let (code, text) = f.run_env(&["--apply", args[0], args[1]], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(!exists(&f.wt("open").join("target/debug/big")), "{text}");
}

/// Every thread counts: a process whose main thread is a zombie while a worker
/// thread sits inside the worktree keeps it (stand-in /proc).
#[test]
fn a_worker_thread_inside_keeps_the_worktree() {
    let f = fixture();
    let proc = f.root.join("proc");
    fake_thread(&proc, "88", "88", "Z", None);
    fake_thread(&proc, "88", "89", "S", Some(&f.wt("open")));
    let proc_s = proc.to_str().unwrap().to_string();
    let env = [("PRUNE_WORKTREES_TEST_PROC", proc_s.as_str())];
    let (code, text) = f.run_env(&["--apply", "--reclaim-targets", "tools/tls-3-doing"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("skip    /open: a live process is inside"),
        "{text}"
    );
    assert!(exists(&f.wt("open").join("target/debug/big")), "{text}");

    // pid 1, when readable, is checked like any other.
    std::fs::remove_dir_all(proc.join("88")).unwrap();
    fake_thread(&proc, "1", "1", "S", Some(&f.wt("open")));
    let (code, text) = f.run_env(&["--apply", "--reclaim-targets", "tools/tls-3-doing"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("skip    /open: a live process is inside"),
        "pid 1: {text}"
    );
    assert!(exists(&f.wt("open").join("target/debug/big")), "{text}");
}

/// `PRUNE_WORKTREES_TEST_PIDS` reads only the pids listed (from the real
/// /proc): a process inside `acc` that is not listed is not seen, the listed one
/// inside `live` is. This is what keeps the fixture runs hermetic.
#[test]
fn the_pid_filter_reads_only_the_listed_pids() {
    let f = fixture();
    let mut stranger = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(f.wt("acc"))
        .spawn()
        .unwrap();
    let (code, text) = f.run(&[]);
    let _ = stranger.kill();
    let _ = stranger.wait();
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("TEST HOOK: PRUNE_WORKTREES_TEST_PIDS="),
        "{text}"
    );
    assert!(text.contains("remove  /acc (tools/tls-1-done): "), "{text}");
    assert!(
        text.contains("skip    /live: a live process is inside"),
        "{text}"
    );
}

/// A pid it cannot read is read again, up to `UNREADABLE_RETRIES` times: a
/// process caught mid-exit (its cwd already dropped, its state not yet Z) is
/// readable or gone a moment later. Driven in-process on a stand-in /proc, with
/// `time.sleep` replaced by a step that changes the stand-in (no real wait, no
/// race). Also: a dead (X) or zombie (Z) thread holds nothing, and pid 1 is not
/// retried. A pid that stays unreadable is still reported (and an apply then
/// refuses: `an_unreadable_process_refuses_apply`).
#[test]
fn an_unreadable_pid_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let proc = dir.path().join("proc");
    // Stand-in pids above the kernel's pid_max (4194304): never this test's own pid.
    for pid in ["9000042", "9000043", "9000044", "1"] {
        fake_thread(&proc, pid, pid, "S", None);
    }
    fake_thread(&proc, "9000045", "9000045", "X", None);
    fake_thread(&proc, "9000046", "9000046", "Z", None);
    let py = r#"
import importlib.machinery, importlib.util, os, shutil, sys, types
loader = importlib.machinery.SourceFileLoader("prune_worktrees", sys.argv[1])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("prune_worktrees", loader))
loader.exec_module(m)
proc = sys.argv[2]
m.TEST_PROC = proc
def run(pid, step):
    sleeps = []
    def sleep(s):
        sleeps.append(s)
        step(len(sleeps))
    m.time = types.SimpleNamespace(sleep=sleep)
    m.TEST_PIDS = pid
    paths, unreadable = m.live_paths()
    return paths, unreadable, len(sleeps)
def cwd_after(n):
    return lambda k: k == n and os.symlink("/srv-x", f"{proc}/9000042/task/9000042/cwd")
def gone_after(n):
    return lambda k: k == n and shutil.rmtree(f"{proc}/9000043")
nothing = lambda k: None
r = run("9000042", cwd_after(2))
assert "/srv-x" in r[0] and r[1] == [] and r[2] == 2, ("readable on the 3rd read", r)
r = run("9000043", gone_after(3))
assert r[1] == [] and r[2] == 3, ("gone on the 4th read", r)
r = run("9000044", nothing)
assert r[1] == ["9000044"] and r[2] == m.UNREADABLE_RETRIES, ("stays unreadable", r)
r = run("1", nothing)
assert r[1] == ["1"] and r[2] == 0, ("pid 1 not retried", r)
for pid in ("9000045", "9000046"):
    r = run(pid, nothing)
    assert r[1] == [] and r[2] == 0, ("a dead or zombie thread holds nothing", pid, r)
print("ok")
"#;
    let mut cmd = std::process::Command::new("python3");
    clean_env(&mut cmd);
    let out = cmd.args(["-c", py, PRUNE]).arg(&proc).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.trim() == "ok", "{text}");
}

/// `--apply` with a test hook set refuses on the real repository (/work/alsem).
/// Safe by construction: a branch no worktree is on, so even a broken guard
/// deletes nothing, and no shell hook is set. Skipped where /work/alsem is not.
#[test]
fn a_test_hook_refuses_apply_on_the_real_repo() {
    if !Path::new("/work/alsem/.git").is_dir() {
        return;
    }
    let empty = tempfile::tempdir().unwrap();
    let mut cmd = std::process::Command::new("python3");
    cmd.arg(PRUNE);
    clean_env(&mut cmd);
    let out = cmd
        .env("PRUNE_WORKTREES_TEST_PROC", empty.path())
        .args([
            "--repo",
            "/work/alsem",
            // Three independent guards: the refusal, a branch that matches nothing, and all of /work protected.
            "--protect",
            "/work",
            "--apply",
            "--reclaim-targets",
            "tls-229-test/no-such-branch",
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("REFUSED: a test hook is set and this is the real repository"),
        "{text}"
    );
}
