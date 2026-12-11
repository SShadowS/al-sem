//! ⟨TLS-306⟩ Every Python script under `scripts/` re-runs itself under python3
//! when bash or sh reads it, so its docstring's backticks never run as
//! commands. `bash scripts/cdo-speed` ran `perf stat` and
//! `scripts/merge-and-push` from the docstring twice on 2026-12-11.
//!
//! The guard is the line right after the shebang:
//! `''''exec python3 "$0" "$@" #'''`. To the shell it is `exec python3 ...`
//! (the empty quotes vanish, `#` starts a comment); to Python it is a string
//! statement. A string before the docstring takes `__doc__`, so the docstring
//! after it is written `__doc__ = """..."""` (the `--help` text is unchanged).
//!
//! Proofs (2026-12-11), each break then its revert:
//! 1. The guard line removed from scripts/cdo-speed ->
//!    `every_python_script_carries_the_guard` FAILED ("scripts/cdo-speed: line 2
//!    is not the guard"); restored, passed.
//! 2. The check's bare-docstring rule disabled (`if false && ...`) ->
//!    `the_guard_check_tells_good_from_bad` FAILED ("missed:" the guarded
//!    snippet with a bare `"""Doc."""`); restored, passed.
//! 3. [`GUARD`] made a `#` comment -> `bash_or_sh_runs_no_docstring_command`
//!    FAILED ("bash ran the docstring's command"); restored, passed.

use std::path::{Path, PathBuf};

/// The guard line's text (it may carry a trailing comment).
const GUARD: &str = r#"''''exec python3 "$0" "$@" #'''"#;

/// Why a script's text lacks the guard, or None: not Python, or guarded.
fn unguarded(text: &str) -> Option<&'static str> {
    let mut lines = text.lines();
    let shebang = lines.next()?;
    if !(shebang.starts_with("#!") && shebang.contains("python")) {
        return None;
    }
    if !lines.next().is_some_and(|l| l.starts_with(GUARD)) {
        return Some("line 2 is not the guard");
    }
    // The first statement after the guard: a bare docstring would lose `__doc__`.
    let next = lines
        .map(str::trim_start)
        .find(|l| !l.is_empty() && !l.starts_with('#'));
    if next.is_some_and(|l| {
        ["\"\"\"", "'''", "r\"\"\"", "r'''"]
            .iter()
            .any(|q| l.starts_with(q))
    }) {
        return Some("a bare docstring after the guard (write `__doc__ = \"\"\"...`)");
    }
    None
}

/// Every file under `dir`, recursively.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn every_python_script_carries_the_guard() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let mut all = Vec::new();
    files(&root, &mut all);
    let mut python = 0;
    let mut bad = Vec::new();
    for p in all {
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue; // not text: no shebang to read
        };
        if text.starts_with("#!") && text.lines().next().unwrap().contains("python") {
            python += 1;
        }
        if let Some(why) = unguarded(&text) {
            bad.push(format!("{}: {why}", p.display()));
        }
    }
    // The walk found the scripts (cdo-speed, the hook, ...), not an empty folder.
    assert!(python >= 10, "only {python} Python scripts under scripts/");
    assert!(
        bad.is_empty(),
        "Python scripts without the TLS-306 guard:\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_guard_check_tells_good_from_bad() {
    let sb = "#!/usr/bin/env python3\n";
    let good = format!("{sb}{GUARD} # why\n# cdo-slot-guard: none\n__doc__ = \"\"\"Doc.\"\"\"\n");
    assert_eq!(unguarded(&good), None);
    assert_eq!(unguarded("#!/bin/bash\necho hi\n"), None);
    for bad in [
        format!("{sb}\"\"\"Doc.\"\"\"\n"),
        format!("{sb}# cdo-slot-guard: none\n{GUARD}\n"),
        format!("{sb}{GUARD}\n# cdo-slot-guard: none\n\"\"\"Doc.\"\"\"\n"),
    ] {
        assert!(unguarded(&bad).is_some(), "missed:\n{bad}");
    }
}

/// The guard itself, under bash and sh: a docstring's backtick command never
/// runs, Python does, with the arguments and the docstring intact.
#[test]
fn bash_or_sh_runs_no_docstring_command() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fixture");
    std::fs::write(
        &script,
        format!(
            "#!/usr/bin/env python3\n{GUARD}\n__doc__ = \"\"\"Doc `touch sentinel` end.\"\"\"\n\
             import sys\nprint(__doc__, sys.argv[1:])\n"
        ),
    )
    .unwrap();
    for sh in ["bash", "sh"] {
        let out = crate::clean_env::command(sh)
            .arg(&script)
            .args(["a", "b c"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            !dir.path().join("sentinel").exists(),
            "{sh} ran the docstring's command: {out:?}"
        );
        assert_eq!(
            (out.status.code(), text.trim_end()),
            (Some(0), "Doc `touch sentinel` end. ['a', 'b c']"),
            "{sh}: {out:?}"
        );
    }
}
