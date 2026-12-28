//! ⟨TLS-512⟩ `tree-sitter-al.commit` is the one place that names the grammar: every workflow
//! builds with it, never with a branch, and the shell that reads it refuses what is no commit.

use std::path::Path;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const GRAMMAR: &str = "repository: SShadowS/tree-sitter-al";

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(ROOT).join(path))
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .replace("\r\n", "\n")
}

/// The named commit, and the stamp in the engine names it too (until TLS-512's third step
/// makes the stamp from the file).
#[test]
fn the_file_holds_one_commit_and_the_stamp_names_it() {
    let text = read("tree-sitter-al.commit");
    let commit = text.strip_suffix('\n').expect("one line");
    assert_eq!(commit.len(), 40, "{commit:?}");
    assert!(
        commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{commit:?}"
    );
    let stamp = read("src/engine/gate/cache_prune.rs");
    let named = format!("-{}-native\";", &commit[..8]);
    assert!(
        stamp
            .lines()
            .any(|l| l.starts_with("pub const CACHE_VERSION_GRAMMAR") && l.ends_with(&named)),
        "CACHE_VERSION_GRAMMAR does not name {commit}"
    );
}

/// A checkout of the grammar takes the commit that a step read from the file. `main` stands in
/// grammar-drift.yml only, which builds nothing.
#[test]
fn every_grammar_checkout_takes_the_named_commit() {
    let mut seen = Vec::new();
    for dir in [".github/workflows", ".github/actions/grammar"] {
        for entry in std::fs::read_dir(Path::new(ROOT).join(dir)).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let text = read(&format!("{dir}/{name}"));
            for (k, step) in text.split("\n      - ").enumerate() {
                if !step.contains("actions/checkout@") || !step.contains("tree-sitter-al") {
                    continue;
                }
                let at = format!("{name}, step {k}");
                // The action's file has two steps in this one piece: its own reader and the checkout.
                assert_eq!(step.matches(GRAMMAR).count(), 1, "{at}");
                let after = &step[step.find(GRAMMAR).unwrap()..];
                let refs: Vec<&str> = after
                    .lines()
                    .filter_map(|l| l.trim().strip_prefix("ref: "))
                    .collect();
                let want = match name.as_str() {
                    "grammar-drift.yml" => "main",
                    "action.yml" => "${{ steps.file.outputs.commit }}",
                    _ => "${{ steps.grammar.outputs.commit }}",
                };
                assert_eq!(refs, [want], "{at}");
                seen.push(name.clone());
            }
            // The rest go through the action.
            let uses = text.matches("uses: ./.github/actions/grammar\n").count();
            seen.extend(std::iter::repeat_n(name, uses));
        }
    }
    seen.sort();
    let count = |n: &str| seen.iter().filter(|s| *s == n).count();
    for (name, want) in [
        ("action.yml", 1),
        ("build-and-deploy.yml", 4),
        ("build-binaries.yml", 3),
        ("ci.yml", 4),
        ("gate-cache.yml", 1),
        ("gate.yml", 1),
        ("grammar-drift.yml", 1),
        ("suite.yml", 2),
    ] {
        assert_eq!(count(name), want, "{name}: {seen:?}");
    }
    assert_eq!(seen.len(), 17, "a checkout in a file not listed: {seen:?}");

    // What the caller asked for reaches each of them, so that another commit than the file's fails.
    for (name, passed, want) in [
        ("ci.yml", "expected: ${{ inputs.grammar_ref }}\n", 4),
        ("ci.yml", "grammar_ref: ${{ inputs.grammar_ref }}\n", 1),
        ("gate.yml", "grammar_ref: ${{ inputs.grammar }}\n", 1),
    ] {
        let text = read(&format!(".github/workflows/{name}"));
        assert_eq!(text.matches(passed).count(), want, "{name}: {passed}");
    }
}

/// Each `run: |` block of `text` that holds `what`: its lines, up to an empty line or the next step.
fn run_blocks(text: &str, what: &str) -> Vec<String> {
    text.split("run: |\n")
        .skip(1)
        .map(|rest| {
            let block = rest
                .lines()
                .take_while(|l| !l.is_empty() && !l.trim_start().starts_with("- "));
            block.collect::<Vec<_>>().join("\n")
        })
        .filter(|b| b.contains(what))
        .collect()
}

/// The step right after each grammar checkout reads the wanted commit again, not from the step
/// that gave `ref:`. A lost or renamed step id leaves `ref:` empty, and the checkout then takes
/// the grammar's `main` without a word.
#[cfg(unix)]
#[test]
fn a_checkout_at_another_commit_fails() {
    let dir = tempfile::tempdir().unwrap();
    let grammar = dir.path().join("tree-sitter-al");
    std::fs::create_dir_all(&grammar).unwrap();
    crate::git::run(&grammar, &["init", "-q", "-b", "main"]);
    let wanted = crate::grammar_commit(&grammar, "wanted", "g");
    let main = crate::grammar_commit(&grammar, "main", "g");
    let pin = dir.path().join("tree-sitter-al.commit");
    // (the file, what the caller asks for, the commit checked out, the action, suite and gate)
    let cases = [
        (Some(&wanted), "", &wanted, true, true),
        (Some(&wanted), "", &main, false, false),
        (Some(&wanted), wanted.as_str(), &main, false, false),
        (None, wanted.as_str(), &wanted, false, true),
        (None, wanted.as_str(), &main, false, false),
        (None, "", &main, false, false),
    ];
    for (file, count) in [
        (".github/actions/grammar/action.yml", 1),
        (".github/workflows/suite.yml", 2),
        (".github/workflows/gate.yml", 1),
    ] {
        let text = read(file);
        for after in text.split(GRAMMAR).skip(1) {
            let next = after.split("- name: ").nth(1).expect("a step after it");
            assert!(next.starts_with("The grammar is that commit\n"), "{file}");
            assert!(!next.contains("steps."), "{file}: {next}");
        }
        let scripts = run_blocks(&text, "git -C tree-sitter-al rev-parse HEAD");
        assert_eq!(scripts.len(), count, "{file}");
        for script in &scripts {
            for (named, asked, at, action, inline) in &cases {
                crate::git::run(&grammar, &["checkout", "-q", "--detach", at.as_str()]);
                let _ = std::fs::remove_file(&pin);
                if let Some(named) = named {
                    std::fs::write(&pin, format!("{named}\n")).unwrap();
                }
                let run = crate::clean_env::command("bash")
                    .args(["-eo", "pipefail", "-c", script])
                    .current_dir(dir.path())
                    .env("ASKED", asked)
                    .output()
                    .unwrap();
                let want = if file.contains("actions") {
                    action
                } else {
                    inline
                };
                assert_eq!(
                    run.status.success(),
                    *want,
                    "{file}: file {named:?}, asked {asked:?}, at {at}"
                );
            }
        }
    }
}

/// The shell of the three readers, run: the action's, and the one in suite.yml and gate.yml,
/// where a tree from before the file takes the caller's commit.
#[cfg(unix)]
#[test]
fn the_readers_refuse_what_names_no_commit() {
    let (a, b) = ("a".repeat(40), "b".repeat(40));
    let good = format!("{a}\n");
    // As a checkout on Windows may write it.
    let crlf = format!("{a}\r\n");
    // (file, what the caller asks for, the action's answer, suite's and gate's)
    let cases = [
        (Some(good.as_str()), "", Some(&a), Some(&a)),
        (Some(crlf.as_str()), a.as_str(), Some(&a), Some(&a)),
        (Some(good.as_str()), a.as_str(), Some(&a), Some(&a)),
        (Some(good.as_str()), b.as_str(), None, None),
        (Some("aaaaaaaa\n"), "", None, None),
        (Some("main\n"), "", None, None),
        (None, b.as_str(), None, Some(&b)),
        (None, "", None, None),
        (None, "main", None, None),
    ];
    for (file, var) in [
        (".github/actions/grammar/action.yml", "EXPECTED"),
        (".github/workflows/suite.yml", "ASKED"),
        (".github/workflows/gate.yml", "ASKED"),
    ] {
        let text = read(file);
        let scripts = run_blocks(&text, "commit=$commit");
        let want = if file.ends_with("suite.yml") { 2 } else { 1 };
        assert_eq!(scripts.len(), want, "{file}");
        for script in &scripts {
            for (pin, asked, action, inline) in &cases {
                let dir = tempfile::tempdir().unwrap();
                if let Some(pin) = pin {
                    std::fs::write(dir.path().join("tree-sitter-al.commit"), pin).unwrap();
                }
                let out = dir.path().join("out");
                std::fs::write(&out, "").unwrap();
                let run = crate::clean_env::command("bash")
                    .args(["-eo", "pipefail", "-c", script])
                    .current_dir(dir.path())
                    .env(var, asked)
                    .env("GITHUB_OUTPUT", &out)
                    .output()
                    .unwrap();
                let want = if var == "EXPECTED" { action } else { inline };
                let at = format!("{file}: file {pin:?}, asked {asked:?}");
                assert_eq!(run.status.success(), want.is_some(), "{at}");
                let got = std::fs::read_to_string(&out).unwrap();
                let want = want.map_or(String::new(), |c| format!("commit={c}\n"));
                assert_eq!(got, want, "{at}");
                if want.is_empty() {
                    let said = String::from_utf8_lossy(&run.stdout).into_owned();
                    assert!(said.contains("::error::"), "{at}: {said}");
                }
            }
        }
    }
}

/// `ci-steps` and `cdo-gate` look for the grammar where the build does: the variable, the
/// checkout's own folder, and for a commit that one is not at the worktrees' shared folder.
#[cfg(unix)]
#[test]
fn the_scripts_look_where_the_build_does() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    crate::git::run(&root, &["init", "-q"]);
    let own = root.join("tree-sitter-al");
    std::fs::create_dir(&own).unwrap();
    crate::git::run(&own, &["init", "-q"]);
    crate::git::run(&own, &["commit", "-q", "--allow-empty", "-m", "g"]);
    let head = crate::git::run(&own, &["rev-parse", "HEAD"]).stdout;
    let head = String::from_utf8(head).unwrap().trim().to_owned();
    let (shared, missing) = ("a".repeat(40), "b".repeat(40));
    let shared_dir = root.join(".git/grammar").join(&shared);
    let other = root.join("other");
    for d in [&shared_dir, &other] {
        std::fs::create_dir_all(d).unwrap();
    }
    for (script, name) in [
        ("scripts/ci-steps", "grammar_dir"),
        ("scripts/cdo-gate", "pass_grammar_dir"),
    ] {
        let text = read(script);
        let start = text.find(&format!("\n{name}() {{\n")).expect(name);
        let body = &text[start..];
        let body = &body[..body.find("\n}\n").expect("its end") + 3];
        for (pin, var, want) in [
            (&head, "", &own),
            (&shared, "", &shared_dir),
            (&missing, "", &own),
            (&shared, other.to_str().unwrap(), &other),
        ] {
            std::fs::write(root.join("tree-sitter-al.commit"), format!("{pin}\n")).unwrap();
            let out = crate::clean_env::command("bash")
                .args(["-uo", "pipefail", "-c", &format!("repo=$PWD{body}{name}")])
                .current_dir(&root)
                .env("TREE_SITTER_AL_PATH", var)
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim(),
                want.to_str().unwrap(),
                "{script}: {pin}, {var:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    // The build looks in its own folder only: a ci-steps step tells it of the shared one.
    let text = read("scripts/ci-steps");
    let start = text.find("\ngrammar_dir() {\n").unwrap();
    let after = text[start..].find("\nrequire_grammar() {\n").unwrap() + start;
    let end = after + text[after..].find("\n}\n").unwrap() + 3;
    let body = &text[start..end];
    for (pin, dir, told) in [
        (&head, &own, ""),
        (&shared, &shared_dir, shared_dir.to_str().unwrap()),
    ] {
        std::fs::write(root.join("tree-sitter-al.commit"), format!("{pin}\n")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/node-types.json"), "[]").unwrap();
        let run = format!("{body}require_grammar && echo \"[$TREE_SITTER_AL_PATH]\"");
        let out = crate::clean_env::command("bash")
            .args(["-uo", "pipefail", "-c", &run])
            .current_dir(&root)
            .env("TREE_SITTER_AL_PATH", "")
            .output()
            .unwrap();
        let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert_eq!(said.trim(), format!("[{told}]"), "{pin}");
    }
}

/// The nightly's version check reads the first line only: a later line names the grammar.
#[test]
fn the_nightly_check_reads_the_first_line() {
    let text = read(".github/workflows/build-binaries.yml");
    let calls: Vec<&str> = text.split("v=$(\"$bin\" --version)\n").skip(1).collect();
    assert_eq!(calls.len(), 2);
    for after in calls {
        let first = after.find("v=${v%%$'\\n'*}").expect("takes the first line");
        assert!(
            first < after.find("[[ \"$v\" == ").unwrap(),
            "before it compares"
        );
    }
}
