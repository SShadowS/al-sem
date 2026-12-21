//! ⟨TLS-447⟩ No pipe whose early end a pipefail script can misread. Under `set -o pipefail` a
//! pipeline's status is its last failing member's. `cmd | grep -q x` stops reading at the first
//! match; if `cmd` is still writing it dies of SIGPIPE, the pipeline reads 141, and an
//! `if`/`&&` takes the match for "none". gh-gate's privacy-override guard failed open that way
//! in CI (5 % of runs with a 64 KB environment). The same holds for a `| head` whose status is
//! read. The fix for any hit: read the value whole first, then a here-string
//! (`grep -q x <<<"$v"`), or a shell builtin (`compgen -e`).
//!
//! Exceptions: none since TLS-448 fixed cdo-slot's two sites. A hit in a file that cannot land
//! with the change that finds it (the two-step rule) is listed in `EXCEPTIONS` with the card
//! that fixes it; each entry must waive exactly one hit.

use std::path::Path;

/// (file, a text the line holds, the card that removes it).
const EXCEPTIONS: &[(&str, &str, &str)] = &[];

/// Does the script set pipefail anywhere (`set -o pipefail`, `set -euo pipefail`, ...)?
fn sets_pipefail(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim_start();
        !l.starts_with('#') && l.contains("set -") && l.contains("pipefail")
    })
}

/// The logical lines of a script: a line ending in `|` or `\` joins the next. (1-based line
/// of the first physical line, text.)
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut cur: Option<(usize, String)> = None;
    for (i, l) in text.lines().enumerate() {
        let (n, mut s) = cur.take().unwrap_or((i + 1, String::new()));
        let t = l.trim_end();
        let cont = t.ends_with('|') || t.ends_with('\\');
        s.push_str(t.strip_suffix('\\').unwrap_or(t));
        s.push(' ');
        if cont {
            cur = Some((n, s));
        } else {
            out.push((n, s));
        }
    }
    out.extend(cur);
    out
}

/// After a pipe at byte `i`: the command word (past `command` and `VAR=x` prefixes), the
/// option words of its segment (any position, up to `--`), and the text after the segment.
fn piped_into(line: &str, i: usize) -> (&str, Vec<&str>, &str) {
    let start = i + 1 + usize::from(line.as_bytes().get(i + 1) == Some(&b'&'));
    let rest = &line[start..];
    let end = rest.find(['|', ';', ')', '&']).unwrap_or(rest.len());
    let mut words = rest[..end]
        .split_whitespace()
        .skip_while(|w| *w == "command" || (w.contains('=') && !w.starts_with('-')));
    let cmd = words.next().unwrap_or("");
    let opts = words
        .take_while(|w| *w != "--")
        .filter(|w| w.starts_with('-'))
        .collect();
    (cmd, opts, &rest[end..])
}

/// `line` with single-quoted text blanked to `x` (a pattern's `;` or `|`, a usage string) and a
/// trailing `#` comment cut. Double-quoted text stays: `"$(a | head)"` holds real pipes.
fn mask(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut single, mut double, mut prev) = (false, false, ' ');
    for c in line.chars() {
        match c {
            '\'' if !double => {
                single = !single;
                out.push(c);
            }
            '"' if !single => {
                double = !double;
                out.push(c);
            }
            '#' if !single && !double && prev.is_whitespace() => break,
            _ if single => out.push('x'),
            _ => out.push(c),
        }
        prev = c;
    }
    out
}

/// The byte offsets of single pipes `|` and `|&` in `line` (not `||`).
fn pipes(line: &str) -> Vec<usize> {
    let b = line.as_bytes();
    (0..b.len())
        .filter(|&i| b[i] == b'|' && b.get(i + 1) != Some(&b'|') && (i == 0 || b[i - 1] != b'|'))
        .collect()
}

/// The lint's hits in one script text: (line, what).
fn hits(text: &str) -> Vec<(usize, &'static str)> {
    if !sets_pipefail(text) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (n, line) in logical_lines(text) {
        let line = mask(&line);
        if line.trim_start().starts_with('#') {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        for i in pipes(&line) {
            let (cmd, opts, after) = piped_into(&line, i);
            if matches!(cmd, "grep" | "egrep" | "fgrep")
                && opts.iter().any(|o| {
                    matches!(*o, "--quiet" | "--silent")
                        || (!o.starts_with("--") && o.contains('q'))
                })
            {
                out.push((n, "a pipe into grep -q"));
            }
            if cmd == "head" {
                let after = after.trim_start();
                // `cmd | head && x`, or `$( ... | head ...) &&` / `||`: the status is read.
                let tail = after.strip_prefix(')').unwrap_or(after).trim_start();
                let read = tail.starts_with("&&") || tail.starts_with("||");
                // `if`/`while`/`until cmd | head`: the condition is its status.
                let cond = matches!(first, "if" | "elif" | "while" | "until" | "!")
                    && !line[..i].contains("$(");
                // A one-line function whose body ends in the head: its status is the call's.
                let func = line.contains("() {") && line.trim_end().ends_with("; }");
                if read || cond || func {
                    out.push((n, "a pipe into head whose status is read"));
                }
            }
        }
    }
    out
}

/// Each shape is caught on literal text, and each safe form passes. Breaks (proofs in
/// /work/.al-sem/tools-notes/tls447/): drop the `q` test -> the grep rows fail; drop the line
/// join -> the split row fails; drop `read` or `func` -> its head row fails.
#[test]
fn the_pipe_lint_catches_each_shape() {
    let pf = "set -uo pipefail\n";
    let caught = [
        "env | grep -q '^ALSEM_PRIVACY_' && red x",
        "if git ls-files -v | grep -q '^[a-zS]'; then",
        "if ! rustup target list | grep -qx \"$T\"; then",
        "a | grep -Eq x || b",
        "a | grep --quiet x",
        "a |\n    grep -q x",
        "a \\\n    | grep -q x",
        "v=$(set -o pipefail; \"$bin\" --version | head -n 1) && [[ -n \"$v\" ]]",
        "field() { { sed -n \"s/^$1=//p\" <<<\"$snap\" || true; } | head -n 1; }",
        "a | grep --silent x",
        "a |& grep -q x",
        "a | egrep -q x",
        "a | grep -e pat -q",
        "a | LC_ALL=C grep -q x",
        "a | command grep -q x",
        "a | head -n 1 && b",
        "if a | head -n 1; then",
        "a | grep -e'foo;bar' -q",
    ];
    for c in caught {
        assert_eq!(hits(&format!("{pf}{c}\n")).len(), 1, "not caught: {c}");
    }
    let safe = [
        "grep -q x <<<\"$v\"",
        "a | grep -c x",
        "a | grep -vxF -f f",
        "a || grep -q x f",
        "v=$(a | head -n 1)",
        "say \"x $(t | head -1)\"",
        "# env | grep -q x",
        "if compgen -e -- ALSEM_PRIVACY_ >/dev/null; then",
        "a | grep -- -q",
        "a | head -n 1 >f; b && c",
        "echo 'usage: env | grep -q x'",
        "a # then env | grep -q x",
    ];
    for s in safe {
        assert_eq!(hits(&format!("{pf}{s}\n")), [], "flagged: {s}");
    }
    // A script without pipefail reads the last member's status: not this lint's case.
    assert_eq!(hits("env | grep -q x && red\n"), []);
}

/// No script under scripts/ has a hit but the listed exceptions, and every exception still
/// matches a hit (so TLS-448 must remove it with its fix). Break: put gh-gate's old guard back
/// -> this fails, naming scripts/gh-gate.
#[test]
fn no_script_misreads_an_early_end_of_a_pipe() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    let mut stack = vec![root.join("scripts")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    files.sort();
    let scripts: Vec<(String, String)> = files
        .iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(p).ok()?;
            Some((
                p.strip_prefix(root).unwrap().to_string_lossy().into_owned(),
                text,
            ))
        })
        .collect();
    let problems = check(&scripts);
    assert!(
        problems.is_empty(),
        "read the value whole first:\n{}",
        problems.join("\n")
    );
}

/// Every hit no exception waives, and every exception that does not waive exactly one hit.
fn check(scripts: &[(String, String)]) -> Vec<String> {
    check_with(scripts, EXCEPTIONS)
}

/// [`check`] with the given exception list.
fn check_with(scripts: &[(String, String)], exceptions: &[(&str, &str, &str)]) -> Vec<String> {
    let mut found = Vec::new();
    let mut used = vec![0usize; exceptions.len()];
    for (rel, text) in scripts {
        let lines: Vec<&str> = text.lines().collect();
        for (n, what) in hits(text) {
            let line = lines[n - 1];
            match exceptions
                .iter()
                .position(|(f, s, _)| f == rel && line.contains(s))
            {
                Some(k) => used[k] += 1,
                None => found.push(format!("{rel}:{n}: {what}: {}", line.trim())),
            }
        }
    }
    for (k, (f, s, card)) in exceptions.iter().enumerate() {
        // Exactly one hit each: an exception never waives a second pipe.
        if used[k] != 1 {
            found.push(format!(
                "exception {f} `{s}` ({card}) waives {} hits, not exactly one",
                used[k]
            ));
        }
    }
    found
}

/// An exception waives one hit, never two: a second pipe on a line like an excepted one is
/// reported. Break: count an exception as used at most once -> this fails.
#[test]
fn an_exception_waives_exactly_one_hit() {
    let line = r#"if ps -o args= -p "$p" | grep -q " _keep "; then"#;
    let field = "field() { { sed -n p <<<\"$s\" || true; } | head -n 1; }";
    let one = format!("set -uo pipefail\n{line}\n{field}\n");
    let two = format!("{one}{line}\n");
    let at = |t: &str| vec![("scripts/cdo-slot".to_string(), t.to_string())];
    // A list of its own: the real one is empty since TLS-448.
    let ex: &[(&str, &str, &str)] = &[
        ("scripts/cdo-slot", r#"| grep -q " _keep ""#, "TLS-X"),
        ("scripts/cdo-slot", "field() { {", "TLS-X"),
    ];
    assert_eq!(check_with(&at(&one), ex), Vec::<String>::new());
    let p = check_with(&at(&two), ex);
    assert!(p.len() == 1 && p[0].contains("waives 2 hits"), "{p:?}");
    let p = check_with(&at("set -uo pipefail\n"), ex);
    assert_eq!(p.len(), 2, "{p:?}");
    // With no exception the two shapes are plain hits.
    assert_eq!(check_with(&at(&one), &[]).len(), 2);
}
