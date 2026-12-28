//! ⟨TLS-512⟩ Which grammar folder a build takes (`crates/al-syntax/grammar.rs`, compiled into
//! its build script), and `cargo run -p xtask -- grammar`, which provides it.

#[path = "../../crates/xtask/src/grammar_cmd.rs"]
#[allow(dead_code)]
mod cmd;
#[path = "../../crates/al-syntax/grammar.rs"]
#[allow(dead_code)]
mod grammar;

use cmd::{move_to, provide, unused};
pub(crate) use grammar::find;
use grammar::{PIN, commit_of, shared};
use std::path::{Path, PathBuf};

/// A grammar repository with two commits, an al-sem checkout that names the first, and no
/// grammar in it yet.
struct Fixture {
    dir: tempfile::TempDir,
    old: String,
    new: String,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::git::run(dir, args).stdout;
    String::from_utf8(out).unwrap().trim().to_owned()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", "c"]);
    git(dir, &["rev-parse", "HEAD"])
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (up, root) = (dir.path().join("upstream"), dir.path().join("al-sem"));
        for repo in [&up, &root] {
            std::fs::create_dir(repo).unwrap();
            git(repo, &["init", "-q", "-b", "main"]);
        }
        let old = commit(&up, "grammar.js", "old");
        let new = commit(&up, "grammar.js", "new");
        commit(&root, ".gitignore", "tree-sitter-al\n");
        commit(&root, PIN, &format!("{old}\n"));
        Fixture { dir, old, new }
    }
    fn root(&self) -> PathBuf {
        // As git spells it: on some machines the temp folder is a link.
        std::fs::canonicalize(self.dir.path().join("al-sem")).unwrap()
    }
    fn upstream(&self) -> PathBuf {
        self.dir.path().join("upstream")
    }
    fn provide(&self, root: &Path) -> Result<(PathBuf, String), String> {
        provide(root, None, self.upstream().to_str().unwrap())
    }
    fn name(&self, root: &Path, commit: &str) {
        std::fs::write(root.join(PIN), format!("{commit}\n")).unwrap();
    }
    fn worktree(&self, name: &str) -> PathBuf {
        let to = self.dir.path().join(name);
        git(
            &self.root(),
            &["worktree", "add", "-q", "--detach", to.to_str().unwrap()],
        );
        to
    }
}

#[test]
fn a_fresh_clone_gets_the_named_grammar_and_a_clean_one_moves() {
    let f = Fixture::new();
    let root = f.root();
    let why = find(&root, None).unwrap_err();
    assert!(why.starts_with("there is no grammar in "), "{why}");
    assert!(
        why.ends_with("Run: cargo run -p xtask -- grammar") && !why.contains('\n'),
        "{why}"
    );
    let own = root.join("tree-sitter-al");
    assert_eq!(f.provide(&root), Ok((own.clone(), f.old.clone())));
    assert_eq!(std::fs::read(own.join("grammar.js")).unwrap(), b"old");

    f.name(&root, &f.new);
    let why = find(&root, None).unwrap_err();
    let says = format!("is at {}, this tree needs {}", &f.old[..8], &f.new[..8]);
    assert!(why.contains(&says), "{why}");
    assert_eq!(f.provide(&root), Ok((own.clone(), f.new.clone())));

    // Someone's change in it: nothing moves, and the file is not left naming another commit.
    std::fs::write(own.join("grammar.js"), "mine").unwrap();
    let why = move_to(&root, None, &f.old, "nowhere").unwrap_err();
    assert!(why.contains("has changes of yours"), "{why}");
    assert_eq!(commit_of(&own), Ok(f.new.clone()));
    assert_eq!(std::fs::read(own.join("grammar.js")).unwrap(), b"mine");
    assert_eq!(grammar::pinned(&root), Ok(f.new.clone()));
    git(&own, &["checkout", "-q", "grammar.js"]);
    assert_eq!(move_to(&root, None, &f.old, "nowhere"), Ok(()));
    assert_eq!(commit_of(&own), Ok(f.old.clone()));
}

#[test]
fn worktrees_share_one_folder_per_commit() {
    let mut f = Fixture::new();
    let root = f.root();
    f.provide(&root).unwrap();
    // A commit the main clone does not have yet.
    f.new = commit(&f.upstream(), "grammar.js", "newer");
    let f = &f;
    let (a, b) = (f.worktree("a"), f.worktree("b"));
    f.name(&a, &f.new);
    f.name(&b, &f.new);
    let both = std::thread::scope(|s| {
        [&a, &b]
            .map(|w| s.spawn(move || f.provide(w)))
            .map(|run| run.join().unwrap())
    });
    let dir = shared(&a, &f.new).unwrap();
    assert_eq!(both[0], Ok((dir.clone(), f.new.clone())));
    assert_eq!(both[1], both[0]);
    let main = root.join("tree-sitter-al");
    assert_eq!(commit_of(&main), Ok(f.old.clone()), "the main clone moved");
    // The shared folder borrows the objects from there: something must keep them.
    let kept = git(&main, &["for-each-ref", "--contains", &f.new]);
    assert!(!kept.is_empty(), "git's clean-up may delete {}", f.new);
    let left: Vec<_> = std::fs::read_dir(dir.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let only = std::slice::from_ref(&dir);
    assert_eq!(left, only, "a half-made folder is left");

    // Once no worktree names it, it is told, not deleted.
    assert_eq!(unused(&root), Ok(vec![]));
    f.name(&a, &f.old);
    f.name(&b, &f.old);
    assert_eq!(unused(&root), Ok(vec![dir.clone()]));
    assert!(dir.is_dir());
}

#[test]
fn a_build_looks_in_order_and_takes_only_the_named_commit() {
    let f = Fixture::new();
    f.provide(&f.root()).unwrap();
    let w = f.worktree("w");
    let (dir, _) = f.provide(&w).unwrap();
    assert_eq!(dir, shared(&w, &f.old).unwrap());
    let up = f.upstream();
    let why = find(&w, Some(up.clone())).unwrap_err();
    assert!(
        why.contains("TREE_SITTER_AL_PATH names that folder"),
        "{why}"
    );
    assert_eq!(provide(&w, Some(up.clone()), "nowhere"), Err(why));
    git(&up, &["checkout", "-q", "--detach", &f.old]);
    assert_eq!(find(&w, Some(up.clone())), Ok((up.clone(), f.old.clone())));
    // Set to nothing counts as not set.
    let unset = find(&w, Some(PathBuf::new()));
    assert_eq!(unset, Ok((dir, f.old.clone())));
    // Its own before the shared one.
    let own = w.join("tree-sitter-al");
    let to = own.to_str().unwrap();
    git(f.dir.path(), &["clone", "-q", up.to_str().unwrap(), to]);
    assert_eq!(find(&w, None), Ok((own, f.old.clone())));
}

#[test]
fn a_folder_without_git_counts_only_with_the_file() {
    let f = Fixture::new();
    // A plain folder in a checkout: git would answer with that checkout's commit.
    let plain = f.root().join("tree-sitter-al");
    std::fs::create_dir(&plain).unwrap();
    let why = find(&f.root(), None).unwrap_err();
    assert!(why.contains("it is no git checkout of its own"), "{why}");
    std::fs::write(plain.join(PIN), format!("{}\r\n", f.old)).unwrap();
    assert_eq!(commit_of(&plain), Ok(f.old.clone()));
    for bad in ["", "main\n", &f.old[..8], &format!("{0}\n{0}\n", f.old)] {
        std::fs::write(plain.join(PIN), bad).unwrap();
        assert!(commit_of(&plain).is_err(), "{bad:?}");
    }
}
