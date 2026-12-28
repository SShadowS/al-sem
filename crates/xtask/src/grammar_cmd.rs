//! `cargo run -p xtask -- grammar`: put the grammar where this checkout's build finds it, at
//! the commit in `tree-sitter-al.commit`. `grammar move <commit>` changes that commit.
//! Tested in `tests/tooling/grammar_cmd.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::grammar::{self, PIN, commit_of, git, pinned, shared};

const URL: &str = "https://github.com/SShadowS/tree-sitter-al";

pub fn run(root: &Path, args: &[String]) -> Result<(), String> {
    let env = std::env::var_os("TREE_SITTER_AL_PATH").map(PathBuf::from);
    match args {
        [] => {
            let (dir, commit) = provide(root, env, URL)?;
            println!("the grammar is in {}, at {commit}", dir.display());
            for old in unused(root)? {
                println!(
                    "no worktree uses {} any more; nothing here deletes it",
                    old.display()
                );
            }
            Ok(())
        }
        [verb, to] if verb == "move" && grammar::is_commit(to) => move_to(root, env, to, URL),
        _ => Err("usage: cargo run -p xtask -- grammar [move <commit, 40 hex digits>]".to_string()),
    }
}

/// What a grammar move owes, said after `gen-syntax` ran.
pub const MOVE_OWES: &str = "\
The grammar is moved: tree-sitter-al.commit and the generated files. What is left to do by hand:
- triage new kinds in crates/al-syntax/src/schema/kind_policy.rs, and NAMED_KIND_COUNT in
  crates/al-syntax/src/raw/mod.rs
- PACK_SCHEMA in src/program/pack/mod.rs, when the kinds shift
- the whole suite on the old grammar and on the new one; a golden may move only for the grammar
- a commit of its own, on a branch that lands alone, once the commit is on the grammar's main";

/// Name `to` in the file and provide it; without it the file is as it was.
pub fn move_to(root: &Path, env: Option<PathBuf>, to: &str, url: &str) -> Result<(), String> {
    let file = root.join(PIN);
    let before =
        std::fs::read(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let write = |bytes: &[u8]| {
        std::fs::write(&file, bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))
    };
    write(format!("{to}\n").as_bytes())?;
    if let Err(why) = provide(root, env, url) {
        write(&before)?;
        return Err(format!("{why}\n{PIN} is as it was"));
    }
    Ok(())
}

/// The folder with the commit this checkout names, made or moved there if need be.
pub fn provide(root: &Path, env: Option<PathBuf>, url: &str) -> Result<(PathBuf, String), String> {
    let missing = match grammar::find(root, env.clone()) {
        Ok(found) => return Ok(found),
        Err(why) => why,
    };
    let commit = pinned(root)?;
    // The folder TREE_SITTER_AL_PATH names is somebody's choice: left alone.
    if env.is_some_and(|d| !d.as_os_str().is_empty()) {
        return Err(missing);
    }
    let own = root.join("tree-sitter-al");
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let git_dir = git(root, &["rev-parse", "--path-format=absolute", "--git-dir"])?;
    // A worktree, or a `tree-sitter-al` that is a link: others build from what it points at.
    if common != git_dir || own.is_symlink() {
        let store = Path::new(common.trim_end_matches(['\r', '\n']))
            .parent()
            .map(|main| main.join("tree-sitter-al"));
        make(&shared(root, &commit)?, store.as_deref(), &commit, url)?;
    } else if own.exists() {
        commit_of(&own)
            .map_err(|why| format!("{}: {why}; move it away and try again", own.display()))?;
        let changed = git(&own, &["status", "--porcelain"])?;
        if !changed.is_empty() {
            return Err(format!(
                "{} has changes of yours, so it stays at its commit:\n{changed}",
                own.display()
            ));
        }
        fetch(&own, &commit)?;
        git(&own, &["checkout", "--quiet", "--detach", &commit])?;
    } else {
        make(&own, None, &commit, url)?;
    }
    grammar::find(root, None)
}

fn fetch(dir: &Path, commit: &str) -> Result<(), String> {
    if git(dir, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_err() {
        // No clean-up: folders of other worktrees may borrow objects from `dir`.
        let args = ["fetch", "--quiet", "--no-auto-gc", "origin", commit];
        git(dir, &args)?;
    }
    Ok(())
}

/// A clone at `dir`, checked out at `commit`: made beside it and renamed into place, so
/// that no build sees half of it, and of two at once the second takes the first's. `store`, a
/// clone on this machine, lends its objects, so nothing is downloaded twice.
fn make(dir: &Path, store: Option<&Path>, commit: &str, url: &str) -> Result<(), String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let parent = dir.parent().expect("a folder in a folder");
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
    let name = format!(
        ".grammar-{}-{}-{}",
        &commit[..8],
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let store = store.filter(|s| commit_of(s).is_ok());
    if let Some(store) = store {
        fetch(store, commit)?;
        // Without a ref, git's clean-up there would delete the objects this folder borrows.
        let keep = format!("refs/al-sem/{commit}");
        git(store, &["update-ref", &keep, commit])?;
    }
    let made = (|| {
        match store {
            Some(s) => {
                let s = s.to_str().ok_or("a path that is not text")?;
                git(
                    parent,
                    &["clone", "--quiet", "--shared", "--no-checkout", s, &name],
                )?
            }
            None => git(parent, &["clone", "--quiet", "--no-checkout", url, &name])?,
        };
        let tmp = parent.join(&name);
        fetch(&tmp, commit)?;
        git(&tmp, &["checkout", "--quiet", "--detach", commit])?;
        std::fs::rename(&tmp, dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))
    })();
    if made.is_err() {
        // Only this run's own half-made folder.
        let _ = std::fs::remove_dir_all(parent.join(&name));
        if commit_of(dir).as_deref() == Ok(commit) {
            return Ok(());
        }
    }
    made
}

/// The shared grammar folders whose commit no worktree of this repository names.
pub fn unused(root: &Path) -> Result<Vec<PathBuf>, String> {
    let list = git(root, &["worktree", "list", "--porcelain"])?;
    let named: Vec<String> = list
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .filter_map(|w| pinned(Path::new(w)).ok())
        .collect();
    let folder = shared(root, "x")?;
    let Ok(entries) = std::fs::read_dir(folder.parent().expect("a folder in a folder")) else {
        return Ok(Vec::new());
    };
    let mut old: Vec<PathBuf> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| grammar::is_commit(n) && !named.iter().any(|c| c == n))
        })
        .collect();
    old.sort();
    Ok(old)
}
