//! ⟨TLS-306⟩ Every Python script under `scripts/` re-runs itself under python3
//! when bash or sh reads it, so its docstring's backticks never run as
//! commands. `bash scripts/cdo-speed` ran `perf stat` and
//! `scripts/merge-and-push` from the docstring twice on 2026-12-11.
//!
//! The guard is the line right after the shebang (line 1 of a `.py` file with
//! no shebang): `''''exec python3 "$0" "$@" || exit 127 #'''`. To the shell it
//! is `exec python3 ...`, and `exit 127` if that exec returns (bash's
//! `execfail`, review r1); the empty quotes vanish and `#` starts a comment. To
//! Python it is a string statement. A string before the docstring takes
//! `__doc__`, so the docstring after it is written `__doc__ = """..."""` (the
//! `--help` text is unchanged).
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
//!
//! Review r1 (2026-12-11), on the new code:
//! 4. [`GUARD`] without `|| exit 127` -> `a_failed_exec_never_reaches_the_docstring`
//!    FAILED ("bash -O execfail ran the docstring's command"); restored, passed.
//! 5. The string-statement rule disabled (`if false && ...`) ->
//!    `the_guard_check_tells_good_from_bad` FAILED ("missed x:" the guarded
//!    snippet with `"""Doc."""`); restored, passed.
//! 6. The guard line removed from scripts/suspend_log.py (no shebang) ->
//!    `every_python_script_carries_the_guard` FAILED ("suspend_log.py: line 1
//!    is not the guard"); restored, passed.
//! 7. A non-UTF-8 rest skipped (`return None`) -> `the_guard_check_tells_good_from_bad`
//!    FAILED ("missed x:" the Latin-1 snippet); restored, passed.

use std::path::{Path, PathBuf};

/// The guard line's text (it may carry a trailing comment).
const GUARD: &str = r#"''''exec python3 "$0" "$@" || exit 127 #'''"#;

/// The length of `b`'s first line, its `\n` included.
fn line_len(b: &[u8]) -> usize {
    b.iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |i| i + 1)
}

/// Python: a first line that is a shebang naming python, or a `.py` name.
fn is_python(name: &str, bytes: &[u8]) -> bool {
    let first = &bytes[..line_len(bytes)];
    name.ends_with(".py") || (first.starts_with(b"#!") && first.windows(6).any(|w| w == b"python"))
}

/// Why the file `name` with bytes `bytes` lacks the guard, or None: not
/// Python, or guarded. Read as bytes: a Python file that is not UTF-8 fails.
fn unguarded(name: &str, bytes: &[u8]) -> Option<String> {
    if !is_python(name, bytes) {
        return None;
    }
    // After a shebang the guard is line 2; with none (a `.py`), line 1.
    let (n, start) = if bytes.starts_with(b"#!") {
        (2, line_len(bytes))
    } else {
        (1, 0)
    };
    if !bytes[start..].starts_with(GUARD.as_bytes()) {
        return Some(format!("line {n} is not the guard"));
    }
    let after = start + line_len(&bytes[start..]);
    let Ok(rest) = std::str::from_utf8(&bytes[after..]) else {
        return Some("not UTF-8: the guard check cannot read it".into());
    };
    // The first statement after the guard: any string-literal expression (a
    // docstring) would lose `__doc__` to the guard.
    let next = rest
        .lines()
        .map(str::trim_start)
        .find(|l| !l.is_empty() && !l.starts_with('#'));
    if next.is_some_and(|l| {
        let l = l.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
        let l = l.trim_start_matches(|c: char| "rRuUbBfF".contains(c));
        l.starts_with(['\'', '"'])
    }) {
        return Some("a string statement after the guard (write `__doc__ = \"\"\"...`)".into());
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
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        // A file that cannot be read fails: it may be a Python script.
        let bytes = match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) => {
                bad.push(format!("{}: cannot be read ({e})", p.display()));
                continue;
            }
        };
        python += usize::from(is_python(&name, &bytes));
        if let Some(why) = unguarded(&name, &bytes) {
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
    let ok = |name: &str, text: &str| assert_eq!(unguarded(name, text.as_bytes()), None, "{text}");
    ok(
        "x",
        &format!("{sb}{GUARD} # why\n# cdo-slot-guard: none\n__doc__ = \"\"\"Doc.\"\"\"\n"),
    );
    ok(
        "x.py",
        &format!("{GUARD} # why\n# cdo-slot-guard: none\nimport sys\n"),
    );
    ok("x", "#!/bin/bash\necho hi\n");
    ok("x", "# a text file\n");
    let bad = |name: &str, bytes: &[u8]| {
        assert!(
            unguarded(name, bytes).is_some(),
            "missed {name}:\n{}",
            String::from_utf8_lossy(bytes)
        )
    };
    bad("x", format!("{sb}\"\"\"Doc.\"\"\"\n").as_bytes());
    bad(
        "x",
        format!("{sb}# cdo-slot-guard: none\n{GUARD}\n").as_bytes(),
    );
    for doc in [
        "\"\"\"Doc.\"\"\"",
        "\"Doc.\"",
        "R\"\"\"Doc.\"\"\"",
        "u'''Doc.'''",
        "(\"Doc.\")",
    ] {
        bad(
            "x",
            format!("{sb}{GUARD}\n# cdo-slot-guard: none\n{doc}\n").as_bytes(),
        );
    }
    // A `.py` without a shebang: the guard on line 1, else red.
    bad("x.py", b"# cdo-slot-guard: none\nimport sys\n");
    bad(
        "x.py",
        format!("# cdo-slot-guard: none\n{GUARD}\n").as_bytes(),
    );
    // Bytes, not text: a guarded file whose rest is not UTF-8 fails, never skips.
    let mut latin1 = format!("{sb}{GUARD}\n# -*- coding: latin-1 -*-\nx = '").into_bytes();
    latin1.extend_from_slice(b"\xe9'\n");
    bad("x", &latin1);
    // An unguarded python shebang with non-UTF-8 bytes is still seen.
    bad("x", b"#!/usr/bin/env python3\nx = '\xe9'\n");
}

/// The fixture: a guarded script whose docstring runs `cmd` if the shell reads it.
fn fixture(dir: &Path, cmd: &str) -> PathBuf {
    let script = dir.join("fixture");
    std::fs::write(
        &script,
        format!(
            "#!/usr/bin/env python3\n{GUARD}\n__doc__ = \"\"\"Doc `{cmd}` end.\"\"\"\n\
             import sys\nprint(__doc__, sys.argv[1:])\n"
        ),
    )
    .unwrap();
    script
}

/// The guard itself, under bash and sh: a docstring's backtick command never
/// runs, Python does, with the arguments and the docstring intact.
#[test]
fn bash_or_sh_runs_no_docstring_command() {
    let dir = tempfile::tempdir().unwrap();
    let script = fixture(dir.path(), "touch sentinel");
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

/// Review r1 (sol, Fable): with bash's `execfail` a failed exec returns, so
/// the guard must exit itself. No python3 on PATH, a builtin in the docstring
/// (no PATH needed to run it): no sentinel, exit 127.
#[test]
fn a_failed_exec_never_reaches_the_docstring() {
    let dir = tempfile::tempdir().unwrap();
    let script = fixture(dir.path(), ": >sentinel");
    let empty = dir.path().join("no-python");
    std::fs::create_dir(&empty).unwrap();
    let out = crate::clean_env::command("/bin/bash")
        .env("PATH", &empty)
        .args(["-O", "execfail"])
        .arg(&script)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        !dir.path().join("sentinel").exists(),
        "bash -O execfail ran the docstring's command: {out:?}"
    );
    assert_eq!(out.status.code(), Some(127), "{out:?}");
}
