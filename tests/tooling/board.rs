//! ⟨TLS-507⟩ `scripts/board`: what build-host, cdo-gate, gh-gate and land tell kraken's board
//! (`kraken coord stage ...`), and that no kraken can change what they do.
//!
//! [`Kraken`] is the stand-in `kraken` those scripts' own tests put first on PATH;
//! `clean_env` keeps every other test off the real board (`KRAKEN_BOARD=off`).

use std::path::Path;

/// What stands in for `kraken`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kraken {
    /// It works, but the script is told to say nothing.
    Off,
    Works,
    /// It takes over a second for `waiting`: a time read again after that is another one.
    Slow,
    Fails,
    /// It ignores TERM and answers after 10 s.
    Hangs,
    Missing,
}

/// The calls the stand-in in `bin` got.
fn log(bin: &Path) -> std::path::PathBuf {
    bin.join("kraken.calls")
}

impl Kraken {
    /// Put it into `bin`, a folder on the script's PATH. Returns the environment to set last.
    pub(crate) fn install(self, bin: &Path) -> Vec<(&'static str, String)> {
        use std::os::unix::fs::PermissionsExt;
        let answer = match self {
            Kraken::Missing => {
                // The machine's own kraken must not be found either.
                let path = std::env::var_os("PATH").unwrap();
                let rest = std::env::split_paths(&path).filter(|d| !d.join("kraken").exists());
                let dirs = std::iter::once(bin.to_path_buf()).chain(rest);
                let path = std::env::join_paths(dirs).unwrap();
                return vec![
                    ("KRAKEN_BOARD", String::new()),
                    ("PATH", path.into_string().unwrap()),
                ];
            }
            Kraken::Off | Kraken::Works => "exit 0",
            Kraken::Slow => "[ \"$4\" != waiting ] || sleep 1.1",
            Kraken::Fails => "echo no such command; echo no such command >&2; exit 3",
            Kraken::Hangs => "trap '' TERM; for i in 1 2 3 4 5 6 7 8 9 10; do sleep 1; done",
        };
        let file = bin.join("kraken");
        let text = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\n{answer}\n",
            log(bin).display()
        );
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let board = if self == Kraken::Off { "off" } else { "" };
        vec![("KRAKEN_BOARD", board.to_string())]
    }
}

/// What the board heard, through the stand-in in `bin`: the run's key, then each call as
/// `<stage> <state> <options>`, `gh: ` before those under `<key>-gh`. Every call must carry that
/// one key and one PID.
pub(crate) fn said(bin: &Path) -> (String, Vec<String>) {
    let text = std::fs::read_to_string(log(bin)).unwrap_or_default();
    let mut one: Option<(&str, &str)> = None;
    let mut lines = vec![];
    for l in text.lines() {
        let w: Vec<&str> = l.split(' ').collect();
        assert_eq!(
            (w[0], w[1], w[4], w[6]),
            ("coord", "stage", "--run", "--pid"),
            "{l}"
        );
        assert!(w[7].parse::<u32>().is_ok(), "{l}");
        let key = w[5].strip_suffix("-gh");
        let run = (key.unwrap_or(w[5]), w[7]);
        assert_eq!(*one.get_or_insert(run), run, "one key, one PID: {text}");
        let gh = if key.is_some() { "gh: " } else { "" };
        lines.push(format!("{gh}{} {} {}", w[2], w[3], w[8..].join(" ")));
    }
    (one.map(|(k, _)| k.to_string()).unwrap_or_default(), lines)
}

/// `text` with every number and every commit id as `#`, and one space for several (a column's
/// width follows its number): what two runs of one script share.
fn unnumbered(text: &str) -> String {
    let words = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.lines().map(words).collect::<Vec<_>>().join("\n");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let word = &rest[..end];
        if word.len() >= 7 && word.chars().all(|c| c.is_ascii_hexdigit()) {
            out.push('#');
            rest = &rest[end..];
        } else if c.is_ascii_digit() {
            out.push('#');
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// `run` (one whole run of a script, its scratch paths cut out: exit and output) gives the same
/// with a kraken that fails, hangs or is missing as with the board off. It gets the stand-in to
/// install and returns also what the board heard ([`said`]'s lines).
pub(crate) fn same_with_any_kraken(run: impl Fn(Kraken) -> (Option<i32>, String, Vec<String>)) {
    let of = |k| {
        let (code, text, lines) = run(k);
        assert_eq!(
            !lines.is_empty(),
            matches!(k, Kraken::Fails | Kraken::Hangs),
            "{k:?}: {text}"
        );
        (code, unnumbered(&text))
    };
    let want = of(Kraken::Off);
    for k in [Kraken::Fails, Kraken::Hangs, Kraken::Missing] {
        assert_eq!(of(k), want, "{k:?}");
    }
}

/// `body` in a script of the four's strictest shell options that sourced scripts/board.
fn helper(k: Kraken, bin: &Path, body: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let text = format!(
        "set -euo pipefail\nsource '{}/scripts/board'\n{body}\n",
        env!("CARGO_MANIFEST_DIR")
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut cmd = crate::clean_env::command("bash");
    cmd.args(["-c", &text]).env("PATH", path).current_dir(bin);
    cmd.envs(k.install(bin)).envs(env.iter().copied());
    let out = cmd.output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code(), String::from_utf8(text).unwrap())
}

/// `ended` is said once, and only for a key something was said about; a KRAKEN_BOARD=off set
/// after the source (land's, for its steps) does not silence the script itself. The lane comes
/// from KRAKEN_AGENT, the card from FLOW_CARD unless the caller names cards.
#[test]
fn board_says_each_end_once_with_the_lane_and_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let body = "export KRAKEN_BOARD=off\n\
                board testing ended K --exit 1\n\
                board testing waiting K --where laptop\n\
                board testing running K-gh --card A-2 --card A-3\n\
                board testing ended K --exit 7\n\
                board testing ended K --exit 0\n\
                exit 5";
    let env = [("KRAKEN_AGENT", "lane-engine2"), ("FLOW_CARD", "A-1")];
    let (code, text) = helper(Kraken::Works, dir.path(), body, &env);
    assert_eq!((code, text.as_str()), (Some(5), ""));
    let (key, lines) = said(dir.path());
    assert_eq!(key, "K");
    assert_eq!(
        lines,
        [
            "testing waiting --where laptop --lane engine2 --card A-1",
            "gh: testing running --card A-2 --card A-3 --lane engine2",
            "testing ended --exit 7 --lane engine2 --card A-1",
        ]
    );
    // An agent that is no lane, and no card: neither is named.
    let dir = tempfile::tempdir().unwrap();
    let body = "board github running K";
    let (code, text) = helper(
        Kraken::Works,
        dir.path(),
        body,
        &[("KRAKEN_AGENT", "orchestrator")],
    );
    assert_eq!((code, text.as_str()), (Some(0), ""));
    assert_eq!(said(dir.path()).1, ["github running "]);
    // ⟨TLS-508⟩ KRAKEN_CARD wins over FLOW_CARD: kraken reads it itself, unless it gets a --card.
    let dir = tempfile::tempdir().unwrap();
    let env = [("KRAKEN_CARD", "A-9"), ("FLOW_CARD", "A-1")];
    let (code, text) = helper(Kraken::Works, dir.path(), body, &env);
    assert_eq!((code, text.as_str()), (Some(0), ""));
    assert_eq!(said(dir.path()).1, ["github running "]);
}

/// Whatever kraken does, a call returns 0, prints nothing and lets the script go on; one that
/// hangs and ignores TERM is killed (after 2 s; it would answer after 10).
#[test]
fn board_takes_any_kraken() {
    for k in [Kraken::Off, Kraken::Fails, Kraken::Hangs, Kraken::Missing] {
        let dir = tempfile::tempdir().unwrap();
        let t0 = std::time::Instant::now();
        let (code, text) = helper(k, dir.path(), "board testing waiting K\necho on", &[]);
        assert_eq!((code, text.as_str()), (Some(0), "on\n"), "{k:?}");
        assert!(t0.elapsed().as_secs() < 8, "{k:?}: {:?}", t0.elapsed());
        let calls = usize::from(matches!(k, Kraken::Fails | Kraken::Hangs));
        assert_eq!(said(dir.path()).1.len(), calls, "{k:?}");
    }
}

/// kraken gets none of the script's descriptors: land and build-host hold their locks on them,
/// and one that outlives its script would keep the lock.
#[cfg(target_os = "linux")]
#[test]
fn board_hands_no_descriptor_to_kraken() {
    let dir = tempfile::tempdir().unwrap();
    let list = "for f in /proc/$$/fd/*; do readlink \"$f\"; done > kraken.fds";
    let body = format!(
        "printf '%s\\n' '#!/bin/bash' '{list}' > kraken\n\
         exec 7> lock-7 9> lock-9 {{high}}> lock-high\nboard testing waiting K"
    );
    let (code, text) = helper(Kraken::Works, dir.path(), &body, &[]);
    assert_eq!((code, text.as_str()), (Some(0), ""));
    let fds = std::fs::read_to_string(dir.path().join("kraken.fds")).unwrap();
    assert!(fds.contains("/dev/null"), "kraken was not called: {fds}");
    assert!(!fds.contains("lock-"), "{fds}");
}
