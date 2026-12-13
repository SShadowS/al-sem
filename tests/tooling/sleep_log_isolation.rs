//! ⟨TLS-237⟩ No test lets a gate script read the host's real suspend log.
//!
//! cdo-speed, cdo-gate, cdo-before-after and ci-steps' perf-bounds step read
//! `/coord/host/sleep.jsonl` (through `scripts/suspend_log.py`) unless
//! `CDO_SLEEP_LOG` names another file, and a suspend logged there turns their
//! verdict VOID (exit 66). On 2026-12-04 a test that set no log of its own
//! (`gate_scripts::speed_gate_refuses_more_rounds_than_routines`) read VOID
//! during a run of real suspends and failed a task gate.
//!
//! The isolation lives in one place: `clean_env` gives every script it starts
//! `CDO_SLEEP_LOG` = [`crate::clean_env::NO_HOST_SLEEP_LOG`], a path no file can
//! have. A test that writes its own log sets its own path after that. Guards:
//! the behaviour (a real reader started through `clean_env` reads that path),
//! and a source tripwire, judged per spawn (see [`unisolated_spawns`]).
//!
//! land is the one script started without the hook: it refuses every declared
//! test hook and reads no log itself, and its tests run it over stub gates
//! (`land_script::Repo::land_cmd`). The tripwire checks that no land test links
//! a real log-reading gate script (`link_scripts`).
//!
//! Scope: `tests/` and `benches/`. `src/` is left out: its product code starts
//! `sh` and configured programs on purpose, and its lib tests start only the
//! test binary itself (`current_exe`), never a repo script.
//!
//! Proofs (2026-12-04; each break made and reverted by hand, green after):
//! - `clean_env`'s `CDO_SLEEP_LOG` line dropped -> the reader test red (on
//!   server1 it answered from the real log: "the log does not cover ...").
//! - `NO_HOST_SLEEP_LOG` pointed at a scratch file with a suspend spanning now
//!   (the real log never written) -> `gate_scripts::speed_gate_refuses_more_
//!   rounds_than_routines` red, exit 66 against 1: the incident, reproduced.
//! - In one run: `Throwaway::speed`'s log line dropped -> `fn speed` named
//!   (its spawn and its `env_clear`); `Repo::slot`'s `clean_env` call dropped ->
//!   `fn slot`; `speed_gate_times_nothing_beside_a_build`'s
//!   `clean_env::command("python3")` made a raw spawn beside the fn's other
//!   `clean_env` calls -> that fn named (per spawn, not per fn).
//! - `"ci-steps"` added to a land test's `link_scripts` list -> red.
//! - `MAY_REMOVE` changed -> `fn land_cmd` named; the statement cut back to its
//!   first `)` -> the self-check red on the `concat!` snippet `b`.
//! - `|| script_var` dropped -> the self-check red on the wrapper snippet `l`.
//! - The binary rule made fn-wide (`body.contains`) -> red on snippet `n`. A
//!   first try showed `j` alone could not tell (its script is also a bound
//!   script variable), and `n` itself first passed for the wrong reason (no
//!   `scripts/` in its file made it an engine-binary file); both fixed.
//!
//! ⟨TLS-289⟩ The same tripwire keeps the host's real CDO slot out (cdo-slot's
//! default folder, /work/.al-sem/cdo-slot: its timings, holds and entries).
//! `clean_env` gives every script a private `CDO_SLOT_DIR`; a spawn that sets
//! its own log instead of going through `clean_env` must set its own slot
//! folder too, and so must a fn that clears the environment. On 2026-12-10
//! `Throwaway::run` cleared it and set only the log: `cdo-speed --warm` waited
//! 16 min in `cdo-slot enter --wait` on the host's timing, which waited on the
//! `ci-steps test` that ran the test. No variable can mark "a test" to the
//! scripts instead: a cleared environment drops it, which is the very hole.
//! Proof (2026-12-10): `Throwaway::run` back to its bare clear with the log
//! alone -> `fn run` named (red); restored, green.
//! Proofs (2026-12-11, review r2, each with Edit, restored, green): `isolates`
//! matching the word `clean_env` -> self-check red on snippet `p`; the
//! `quoted_interpreter` rule dropped -> red on `s`; `script_consts` left empty
//! -> red on `u`; `quoted_interpreter` reading the first quoted string only
//! (the program) -> red on `v`.

use std::path::Path;

// The needles, split so this file's own text matches none of them.
const RAW_NEW: &str = concat!("Command", "::new(");
const CLEAR: &str = concat!(".env", "_clear()");
const SET_LOG: &str = concat!(".env(\"CDO_", "SLEEP_LOG\"");
const SET_SLOT: &str = concat!(".env(\"CDO_", "SLOT_DIR\"");
const SET_CGROUP: &str = concat!(".env(\"CDO_", "GATE_CGROUP\"");
const REMOVE_CGROUP: &str = concat!("env_remove(\"CDO_", "GATE_CGROUP\")");
const REMOVE_LOG: &str = concat!("env_remove(\"CDO_", "SLEEP_LOG\")");
const REMOVE_SLOT: &str = concat!("env_remove(\"CDO_", "SLOT_DIR\")");
const LINK_SCRIPTS: &str = concat!("link_", "scripts(");

/// A spawn statement naming one of these starts a script: a shell or
/// interpreter (directly or behind a wrapper such as `flock`), or a script path
/// (`concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/...")` included).
const SCRIPT_STARTS: [&str; 9] = [
    "\"bash\"",
    "\"python3\"",
    "\"sh\"",
    "scripts/",
    "cdo-speed",
    "cdo-gate",
    "cdo-before-after",
    "ci-steps",
    "host-suspended",
];

/// A command is isolated when it goes through a call of `clean_env` (`scrubbed(`
/// calls it) or gets a log, a slot folder (TLS-289: the log alone left the host's
/// slot in reach) and a container size (TLS-325) of its own. A call, not the word: naming
/// `clean_env::NO_HOST_SLEEP_LOG` isolates nothing (review r1, Fable).
fn isolates(t: &str) -> bool {
    ["clean_env(", "clean_env::command(", "scrubbed("]
        .iter()
        .any(|c| t.contains(c))
        || (t.contains(SET_LOG) && t.contains(SET_SLOT) && t.contains(SET_CGROUP))
}

/// The programs a quoted absolute path may name and still start a script (a
/// shell or interpreter: `"/bin/bash"`, `"/usr/bin/env"`; review r1, sol).
const INTERPRETERS: [&str; 4] = ["bash", "sh", "python3", "env"];

/// Whether a quoted string of `spawn` (a `Command::new(` statement from its
/// call on) is a path to an [`INTERPRETERS`] program: the program, or an
/// argument of a wrapper (`timeout 5 /bin/bash`; review r2, sol).
fn quoted_interpreter(spawn: &str) -> bool {
    spawn.split('"').skip(1).step_by(2).any(|p| {
        INTERPRETERS
            .iter()
            .any(|i| p.rsplit('/').next() == Some(*i))
    })
}

/// The names of `code`'s `const`s and `static`s whose value names a script
/// ([`SCRIPT_STARTS`]): a spawn naming one starts a script (`SLOT`; review r1, sol).
fn script_consts(code: &str) -> Vec<String> {
    code.split([';', '{', '}'])
        .filter_map(|t| {
            let r = t.trim_start();
            let r = r.strip_prefix("pub(crate) ").unwrap_or(r);
            let r = r.strip_prefix("pub ").unwrap_or(r);
            let r = r
                .strip_prefix("const ")
                .or_else(|| r.strip_prefix("static "))?;
            let v: String = r
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            (!v.is_empty() && SCRIPT_STARTS.iter().any(|s| t.contains(s))).then_some(v)
        })
        .collect()
}

/// Naming one of these, a `fn` starts the test binary or an engine binary, not
/// a script.
const BINARIES: [&str; 2] = ["CARGO_BIN_EXE", "current_exe"];

/// The one `fn` that may remove the log and the container size: land refuses every
/// declared test hook (`land_cmd` itself checks which `mem-floor` it runs beside).
const MAY_REMOVE: &str = "land_cmd";

/// The gate scripts that read the log; a land test may link none of them.
const LOG_READERS: [&str; 4] = [
    "\"cdo-gate\"",
    "\"ci-steps\"",
    "\"cdo-speed\"",
    "\"cdo-before-after\"",
];

/// Whether `w` occurs in `s` as a whole identifier.
fn has_word(s: &str, w: &str) -> bool {
    let id = |c: char| c.is_alphanumeric() || c == '_';
    s.match_indices(w).any(|(i, _)| {
        !s[..i].chars().next_back().is_some_and(id)
            && !s[i + w.len()..].chars().next().is_some_and(id)
    })
}

/// The statement around byte `j` of `code`: from after the last `;`, `{` or
/// `}` before it, to its `;`.
fn statement(code: &str, j: usize) -> (usize, usize) {
    let start = code[..j].rfind([';', '{', '}']).map_or(0, |i| i + 1);
    let end = code[j..].find(';').map_or(code.len(), |e| j + e);
    (start, end)
}

/// The name a statement binds (`let [mut] x = ...`), if any.
fn let_name(stmt: &str) -> Option<String> {
    let r = stmt.trim_start().strip_prefix("let ")?.trim_start();
    let r = r.strip_prefix("mut ").unwrap_or(r).trim_start();
    let v: String = r
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!v.is_empty()).then_some(v)
}

/// `src` (one file) without its full-line `//` comments.
fn code_only(src: &str) -> String {
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The spawns of `src` (one file) that may let a script read the host's log,
/// as "fn <name>: <what>". Each raw `Command::new` is judged on its own:
/// - it starts a script when its statement names a [`SCRIPT_STARTS`] entry, or
///   passes a variable the `fn` bound to one (a wrapper such as `timeout` given
///   `&script`), or a file constant that names one ([`script_consts`]), or its
///   program or an argument is a quoted interpreter path ([`quoted_interpreter`]), or its
///   program is an identifier (a variable, constant or call)
///   that is not a binary by the command itself (its argument names one of
///   [`BINARIES`], or the `fn` bound that variable to such an expression), in a
///   file that is not an engine-binary test (one naming `CARGO_BIN_EXE` and no
///   `scripts/`; there a helper takes the binary as a parameter);
/// - such a spawn is isolated only by its own command: its statement
///   [`isolates`] it, or it binds `let [mut] x = ...` and a later statement of
///   the `fn` names `x` and isolates it.
///
/// Also: `.env_clear()` with no `CDO_SLEEP_LOG`, no `CDO_SLOT_DIR` or no
/// `CDO_GATE_CGROUP` set after it in its `fn`, a removed log or container size
/// outside [`MAY_REMOVE`], and a removed slot folder anywhere (TLS-289).
fn unisolated_spawns(src: &str) -> Vec<String> {
    let code = code_only(src);
    let engine_file = code.contains(BINARIES[0]) && !code.contains("scripts/");
    let consts = script_consts(&code);
    let b = code.as_bytes();
    let starts: Vec<usize> = code
        .match_indices("fn ")
        .map(|(i, _)| i)
        .filter(|&i| i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
        .collect();
    let mut bad = Vec::new();
    for (n, &i) in starts.iter().enumerate() {
        let body = &code[i..starts.get(n + 1).copied().unwrap_or(code.len())];
        let name: String = body[3..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        for (j, m) in body.match_indices(RAW_NEW) {
            let (s0, e) = statement(body, j);
            let stmt = &body[s0..e];
            let spawn = &body[j..e];
            // The `let`s of this `fn` before the spawn: (name, statement).
            let earlier: Vec<(String, &str)> = body[..j]
                .split([';', '{', '}'])
                .filter_map(|t| let_name(t).map(|v| (v, t)))
                .collect();
            let arg = body[j + m.len()..e].trim_start();
            let arg = arg.strip_prefix('&').unwrap_or(arg);
            let program: String = arg
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let ident = arg.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && !arg.starts_with("concat!")
                && !arg.starts_with("env!");
            // A binary only by the command's own program: named in its
            // argument, or a variable this `fn` bound to such an expression.
            let binary = BINARIES
                .iter()
                .any(|x| arg.split(')').next().unwrap_or("").contains(x))
                || earlier
                    .iter()
                    .any(|(v, t)| *v == program && BINARIES.iter().any(|x| t.contains(x)));
            // A wrapper (`timeout`, `flock`, ...) passed a variable bound to a script.
            let script_var = earlier
                .iter()
                .any(|(v, t)| has_word(spawn, v) && SCRIPT_STARTS.iter().any(|s| t.contains(s)));
            let script = SCRIPT_STARTS.iter().any(|s| spawn.contains(s))
                || script_var
                || quoted_interpreter(spawn)
                || consts.iter().any(|c| has_word(spawn, c))
                || (ident && !engine_file && !binary);
            if !script || isolates(stmt) {
                continue;
            }
            let later = let_name(stmt)
                .is_some_and(|v| body[e..].split(';').any(|t| has_word(t, &v) && isolates(t)));
            if !later {
                let what: String = body[j..e].chars().take(60).collect();
                bad.push(format!("fn {name}: {}", what.replace('\n', " ")));
            }
        }
        for (j, _) in body.match_indices(CLEAR) {
            if !body[j..].contains(SET_LOG) {
                bad.push(format!("fn {name}: clears the environment, sets no log"));
            }
            if !body[j..].contains(SET_SLOT) {
                bad.push(format!(
                    "fn {name}: clears the environment, sets no slot folder"
                ));
            }
            if !body[j..].contains(SET_CGROUP) {
                bad.push(format!(
                    "fn {name}: clears the environment, states no container size"
                ));
            }
        }
        if body.contains(REMOVE_LOG) && name != MAY_REMOVE {
            bad.push(format!("fn {name}: removes the log"));
        }
        if body.contains(REMOVE_CGROUP) && name != MAY_REMOVE {
            bad.push(format!("fn {name}: removes the stated container size"));
        }
        if body.contains(REMOVE_SLOT) {
            bad.push(format!("fn {name}: removes the slot folder"));
        }
    }
    bad
}

/// The `link_scripts(...)` calls of `src` that link a gate script reading the
/// log (the reader's quoted name, once per call).
fn linked_log_readers(src: &str) -> Vec<String> {
    let code = code_only(src);
    code.match_indices(LINK_SCRIPTS)
        .filter(|(j, _)| !code[..*j].ends_with("fn "))
        .filter_map(|(j, _)| {
            let call = &code[j..statement(&code, j).1];
            LOG_READERS
                .iter()
                .find(|r| call.contains(*r))
                .map(|r| r.to_string())
        })
        .collect()
}

/// Every `.rs` file under `dir`, recursively (no build output).
fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// A real reader (`scripts/host-suspended --overlap`, suspend_log.py's log
/// answer) started through `clean_env` reads [`crate::clean_env::NO_HOST_SLEEP_LOG`]
/// and nothing else: it says that path is not readable.
#[test]
fn a_script_through_clean_env_reads_no_host_sleep_log() {
    let out = crate::clean_env::command("bash")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/host-suspended"
        ))
        .args(["--overlap", "0", "1"])
        .output()
        .expect("run scripts/host-suspended");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains(&format!(
            "missing: {} not readable",
            crate::clean_env::NO_HOST_SLEEP_LOG
        )),
        "the reader read another log: {text}"
    );
}

/// The tripwire's rules, each shown to tell a good snippet from a bad one
/// (written so this file's own text matches none of them).
#[test]
fn the_sleep_log_tripwire_tells_good_from_bad() {
    // Must hit, once each.
    for bad in [
        concat!(
            "fn a() {\n    std::process::Command",
            "::new(\"python3\").arg(SPEED).output();\n}\n"
        ),
        concat!(
            "fn b() {\n    Command",
            "::new(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/scripts/cdo-gate\")).output();\n}\n"
        ),
        concat!(
            "fn c() {\n    Command",
            "::new(\"flock\").arg(lock).arg(\"bash\").arg(script).status();\n}\n"
        ),
        concat!(
            "fn d(script: &Path) {\n    Command",
            "::new(script).output();\n}\n"
        ),
        // A second command beside an isolated one: the first clears nothing.
        concat!(
            "fn e() {\n    let mut a = Command",
            "::new(\"bash\");\n    clean_env(&mut a);\n    Command",
            "::new(\"bash\").arg(GATE).output();\n}\n"
        ),
        concat!(
            "fn f() {\n    let mut a = Command",
            "::new(\"bash\");\n    let mut b = Command",
            "::new(\"bash\");\n    clean_env(&mut b);\n}\n"
        ),
        concat!(
            "fn g() {\n    clean_env::command(\"bash\").env",
            "_clear().env(\"CDO_SLOT_DIR\", d).env(\"CDO_GATE_CGROUP\", c).output();\n}\n"
        ),
        // ⟨TLS-325⟩ The machine's own memory limit: left by a clear, left to a raw
        // spawn, and let back in past `clean_env`.
        concat!(
            "fn w() {\n    cmd.env",
            "_clear().env(\"CDO_SLEEP_LOG\", p).env(\"CDO_SLOT_DIR\", d);\n}\n"
        ),
        concat!(
            "fn x() {\n    Command",
            "::new(\"bash\").arg(GATE).env(\"CDO_SLEEP_LOG\", l).env(\"CDO_SLOT_DIR\", d).output();\n}\n"
        ),
        concat!(
            "fn y() {\n    clean_env::command(\"bash\").env_remove(\"CDO_",
            "GATE_CGROUP\").output();\n}\n"
        ),
        // ⟨TLS-289⟩ A clear that sets the log alone: the host's slot.
        concat!(
            "fn o() {\n    cmd.env",
            "_clear().env(\"CDO_SLEEP_LOG\", p).env(\"CDO_GATE_CGROUP\", c);\n}\n"
        ),
        // ⟨TLS-289⟩ A raw spawn with a log of its own and no slot folder (the
        // log named through clean_env's constant, which isolates nothing).
        concat!(
            "fn p() {\n    Command",
            "::new(\"bash\").arg(GATE).env(\"CDO_SLEEP_LOG\", crate::clean_env::NO_HOST_SLEEP_LOG).output();\n}\n"
        ),
        // ⟨TLS-289 r1, Fable⟩ The old `Throwaway::python3()`: a later statement
        // names `clean_env`'s constant, not a call.
        concat!(
            "fn r() {\n    let mut cmd = std::process::Command",
            "::new(\"python3\");\n    cmd.env(\"CDO_SLEEP_LOG\", crate::clean_env::NO_HOST_SLEEP_LOG);\n    cmd\n}\n"
        ),
        // ⟨TLS-289 r1, sol⟩ An absolute interpreter, and a script named
        // through a file constant.
        concat!(
            "fn s() {\n    Command",
            "::new(\"/bin/bash\").args([x, \"status\"]).output();\n}\n"
        ),
        concat!(
            "const SLOT: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/scripts/cdo-slot\");\n",
            "fn u() {\n    Command",
            "::new(\"timeout\").args([\"5\", SLOT]).output();\n}\n"
        ),
        // ⟨TLS-289 r2, sol⟩ An absolute interpreter as a wrapper's argument.
        concat!(
            "fn v() {\n    Command",
            "::new(\"timeout\").args([\"5\", \"/bin/bash\", x]).output();\n}\n"
        ),
        concat!(
            "fn q() {\n    clean_env::command(\"bash\").env_remove(\"CDO_",
            "SLOT_DIR\").output();\n}\n"
        ),
        concat!(
            "fn h() {\n    clean_env::command(\"bash\").env_remove(\"CDO_",
            "SLEEP_LOG\").output();\n}\n"
        ),
        // A script test file passing a script as a parameter.
        concat!(
            "const S: &str = \"scripts/x\";\nconst A: &str = env!(\"CARGO_BIN_",
            "EXE_alsem\");\nfn i(p: &str) {\n    Command",
            "::new(p).output();\n}\n"
        ),
        // The binary exemption is the command's own (sol r2): `exe` passes,
        // `script` beside it does not.
        concat!(
            "fn j() {\n    let exe = env!(\"CARGO_BIN_EXE_alsem\");\n    ",
            "let script = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/scripts/cdo-speed\");\n    Command",
            "::new(exe).output();\n    Command",
            "::new(script).output();\n}\n"
        ),
        // The same with the script a parameter, which only the per-command
        // binary rule catches (`j`'s script is also a bound script variable), in
        // a script test file (one naming `scripts/`).
        concat!(
            "const S: &str = \"scripts/x\";\nfn n(script: &Path) {\n    let exe = env!(\"CARGO_BIN_EXE_alsem\");\n    Command",
            "::new(exe).output();\n    Command",
            "::new(script).output();\n}\n"
        ),
        // A wrapper given a variable bound to a script (Fable r2).
        concat!(
            "fn l() {\n    let script = root.join(\"scripts/cdo-speed\");\n    Command",
            "::new(\"timeout\").arg(\"5\").arg(&script).output();\n}\n"
        ),
    ] {
        assert_eq!(
            unisolated_spawns(bad).len(),
            1,
            "must hit once: {bad}: {:?}",
            unisolated_spawns(bad)
        );
    }
    // Must pass.
    for good in [
        concat!(
            "fn k() {\n    let exe = env!(\"CARGO_BIN_EXE_alsem\");\n    Command",
            "::new(exe).output();\n}\n"
        ),
        concat!(
            "fn m() {\n    let lock = dir.join(\"lock\");\n    Command",
            "::new(\"timeout\").arg(\"5\").arg(&lock).output();\n}\n"
        ),
        concat!(
            "fn a() {\n    let mut c = Command",
            "::new(\"bash\");\n    c.arg(x);\n    clean_env(&mut c);\n}\n"
        ),
        concat!(
            "fn b() {\n    let c = scrubbed(Command",
            "::new(\"bash\"));\n}\n"
        ),
        concat!(
            "fn c() {\n    Command",
            "::new(\"flock\").args([\"-n\", lock, \"true\"]).status();\n}\n"
        ),
        // An absolute path to a program that is no interpreter.
        concat!(
            "fn c2() {\n    Command",
            "::new(\"/usr/bin/flock\").args([\"-n\", lock, \"true\"]).status();\n}\n"
        ),
        concat!(
            "fn d() {\n    Command",
            "::new(std::env::current_exe().unwrap()).output();\n}\n"
        ),
        concat!(
            "const A: &str = env!(\"CARGO_BIN_",
            "EXE_alsem\");\nfn e(p: &str) {\n    Command",
            "::new(p).output();\n}\n"
        ),
        concat!(
            "fn f() {\n    cmd.env",
            "_clear().env(\"CDO_SLEEP_LOG\", p).env(\"CDO_SLOT_DIR\", d).env(\"CDO_GATE_CGROUP\", c);\n}\n"
        ),
        concat!(
            "fn g() {\n    Command",
            "::new(\"bash\").arg(GATE).env(\"CDO_SLEEP_LOG\", l).env(\"CDO_SLOT_DIR\", d).env(\"CDO_GATE_CGROUP\", c).output();\n}\n"
        ),
        concat!(
            "fn land_cmd() {\n    clean_env::command(\"bash\").env_remove(\"CDO_",
            "SLEEP_LOG\").output();\n}\n"
        ),
    ] {
        assert_eq!(
            unisolated_spawns(good),
            Vec::<String>::new(),
            "must pass: {good}"
        );
    }
    let bad = concat!(
        "let bin = link_",
        "scripts(&r, &[\"land\", \"ci-steps\"]);\n"
    );
    assert_eq!(linked_log_readers(bad), ["\"ci-steps\""]);
    let good = concat!(
        "let bin = link_",
        "scripts(&r, &[\"land\", \"cdo-slot\"]);\n"
    );
    assert!(linked_log_readers(good).is_empty());
}

/// The tripwire over every test and bench source, and land's linked scripts.
#[test]
fn no_test_starts_a_script_past_the_sleep_log_isolation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("tests"), &mut files);
    rust_files(&root.join("benches"), &mut files);
    files.sort();
    let mut bad = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        for hit in unisolated_spawns(&src) {
            bad.push(format!("{}: {hit}", f.display()));
        }
    }
    assert!(
        bad.is_empty(),
        "a test starts a script that may read the host's real suspend log, CDO slot or \
         memory limit (start it through crate::clean_env, or set CDO_SLEEP_LOG, \
         CDO_SLOT_DIR and CDO_GATE_CGROUP on that command): {bad:#?}"
    );
    let land = std::fs::read_to_string(root.join("tests/tooling/land_script.rs")).unwrap();
    assert_eq!(
        linked_log_readers(&land),
        Vec::<String>::new(),
        "a land test links a real gate script, which would read the host's log \
         (land's command carries no CDO_SLEEP_LOG)"
    );
}
