//! Which tree-sitter-al commit this checkout builds with, and which folder has it. Compiled
//! into al-syntax's build script and into `xtask`; `scripts/ci-steps` looks in the same places.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The one place that names the grammar: one line, 40 hex digits. An exported grammar (a
/// `git archive`, which has no git to ask) carries a file of the same name.
pub const PIN: &str = "tree-sitter-al.commit";

/// The commit `dir`'s pin file names.
pub fn pinned(dir: &Path) -> Result<String, String> {
    let path = dir.join(PIN);
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", show(&path)))?;
    let commit = text.trim_end_matches(['\r', '\n']);
    if is_commit(commit) {
        Ok(commit.to_string())
    } else {
        Err(format!(
            "{} does not hold one commit of 40 hex digits",
            show(&path)
        ))
    }
}

pub fn is_commit(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `git -C dir <args>`'s output, without the variables a git hook sets: with them git would
/// answer for the repository the hook runs in, not for `dir`.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
    ] {
        cmd.env_remove(var);
    }
    let out = cmd
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The commit the grammar in `dir` is at.
pub fn commit_of(dir: &Path) -> Result<String, String> {
    if dir.join(PIN).exists() {
        return pinned(dir);
    }
    // The prefix is empty only at a checkout's root: in a plain folder inside al-sem git would
    // answer with al-sem's own commit.
    let out = git(dir, &["rev-parse", "--show-prefix", "HEAD"])?;
    match out.lines().collect::<Vec<_>>()[..] {
        ["", commit] if is_commit(commit) => Ok(commit.to_string()),
        _ => Err("it is no git checkout of its own".to_string()),
    }
}

/// The folder all worktrees of this repository share for grammar `commit`.
pub fn shared(root: &Path, commit: &str) -> Result<PathBuf, String> {
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(Path::new(common.trim_end_matches(['\r', '\n']))
        .join("grammar")
        .join(commit))
}

/// The grammar folder a build of the checkout `root` uses, and its commit: `env`
/// (TREE_SITTER_AL_PATH) when set, else `tree-sitter-al/`, else the shared folder. Only one
/// that is at the commit the checkout names; else one line that says what to do.
pub fn find(root: &Path, env: Option<PathBuf>) -> Result<(PathBuf, String), String> {
    let commit = pinned(root)?;
    let needs = format!("this tree needs {}", &commit[..8]);
    let is = |dir: &Path| match commit_of(dir) {
        Ok(at) => format!("the grammar in {} is at {}", show(dir), &at[..8]),
        Err(why) => format!("the grammar in {} names no commit ({why})", show(dir)),
    };
    let at = |dir: &Path| commit_of(dir).as_deref() == Ok(&commit);
    if let Some(dir) = env.filter(|d| !d.as_os_str().is_empty()) {
        return if at(&dir) {
            Ok((dir, commit))
        } else {
            Err(format!(
                "{}, {needs}. TREE_SITTER_AL_PATH names that folder: unset it, or point it at \
                 a checkout of that commit",
                is(&dir)
            ))
        };
    }
    let own = root.join("tree-sitter-al");
    if at(&own) {
        return Ok((own, commit));
    }
    if let Ok(dir) = shared(root, &commit)
        && at(&dir)
    {
        return Ok((dir, commit));
    }
    let have = if own.exists() {
        is(&own)
    } else {
        format!("there is no grammar in {}", show(&own))
    };
    Err(format!(
        "{have}, {needs}. Run: cargo run -p xtask -- grammar"
    ))
}

/// A path without the `\\?\` that Windows puts before a canonical one.
fn show(path: &Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix(r"\\?\").map_or(s.clone(), str::to_string)
}
