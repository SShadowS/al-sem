//! Writes into the repository tree during a test run must be atomic.
//!
//! `cargo-nextest` runs every test in its own process, all at once. Under
//! `REGEN_TEMP_GOLDENS=1` some tests rewrite committed goldens and fixtures while
//! other tests read them. `std::fs::write` truncates a file and then fills it, so a
//! reader can see it empty or half written. It happened: `output_fixture`'s regen
//! rewrote the MCP-output dependency `.app` in place, a concurrent `explain` loaded
//! the dependency as symbol-only, and a wrong `explain.issuedoc.json` golden was
//! written. The one allowed writer is `regen::write_golden` (no write when the bytes
//! are equal; otherwise a temp file in the same directory, renamed over the target).
//!
//! Two guards:
//! - [`write_golden_never_exposes_a_partial_file`] and
//!   [`write_golden_skips_equal_bytes`] pin the helper itself;
//! - [`regen_paths_write_only_through_write_golden`] pins the USE: it scans every
//!   test source and fails when a function that consults the regen switch writes a
//!   file any other way, directly or through a same-file helper.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::regen;

/// A reader that loops while a writer swaps a file between two contents of
/// different lengths must only ever see one of them, whole. With an in-place
/// `std::fs::write` the reader sees a truncated or empty file within a few swaps.
#[test]
fn write_golden_never_exposes_a_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dep.app");
    let a: Arc<Vec<u8>> = Arc::new(vec![b'a'; 4 << 20]);
    let b: Arc<Vec<u8>> = Arc::new(vec![b'b'; 3 << 20]);
    regen::write_golden(&path, a.as_slice()).unwrap();

    let done = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = {
        let (path, a, b, done, reads) = (
            path.clone(),
            Arc::clone(&a),
            Arc::clone(&b),
            Arc::clone(&done),
            Arc::clone(&reads),
        );
        std::thread::spawn(move || -> Result<(), String> {
            while !done.load(Ordering::Relaxed) {
                let got = std::fs::read(&path).map_err(|e| format!("read failed: {e}"))?;
                if got != *a && got != *b {
                    return Err(format!(
                        "a reader saw a partial file: {} bytes (whole files are {} and {})",
                        got.len(),
                        a.len(),
                        b.len()
                    ));
                }
                reads.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        })
    };
    for i in 0..200 {
        let next = if i % 2 == 0 { &b } else { &a };
        regen::write_golden(&path, next.as_slice()).unwrap();
    }
    done.store(true, Ordering::Relaxed);
    let outcome = reader.join().expect("reader thread");
    assert!(outcome.is_ok(), "{}", outcome.unwrap_err());
    assert!(
        reads.load(Ordering::Relaxed) > 0,
        "precondition: the reader read while the writer wrote"
    );
}

/// A regen that changes nothing writes nothing: the file keeps its modification
/// time, and no temp file is left behind.
#[test]
fn write_golden_skips_equal_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("golden.json");
    std::fs::write(&path, b"{}\n").unwrap();
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    regen::write_golden(&path, b"{}\n").unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        old,
        "equal bytes must not be rewritten"
    );
    regen::write_golden(&path, b"{\"a\": 1}\n").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"a\": 1}\n");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["golden.json"], "no temp file is left behind");
}

/// Calls that write a file in place (or clear a directory a reader may be in).
const RAW_WRITES: &[&str] = &[
    "fs::write(",
    "File::create(",
    "fs::copy(",
    "remove_dir_all(",
    "write_source_app(",
    "write_symbol_app(",
    "write_dependency(",
    "write_dependency_lib(",
];

/// What marks a function as one that writes into the tree on request.
const REGEN_SWITCHES: &[&str] = &["regen_mode()", "regen()", "REMINT_", "REGEN_TEMP_GOLDENS"];

/// Every function in every test source that consults the regen switch writes
/// files only through `regen::write_golden`: no raw write in its body, and no call
/// to a same-file function that does one (followed transitively).
#[test]
fn regen_paths_write_only_through_write_golden() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files = Vec::new();
    collect_rs(&root, &mut files);
    assert!(
        files.len() > 100,
        "precondition: the test sources were found"
    );
    let mut violations = Vec::new();
    let mut regen_fns = 0;
    for file in &files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if rel.replace('\\', "/") == "common/regen.rs" {
            continue;
        }
        let code = strip_comments_and_strings(&std::fs::read_to_string(file).unwrap());
        // The switch tokens are compared on a fn's raw text (`body.raw`): a doc
        // comment above the fn does not count, but a string inside it that
        // names a switch (a message, an env name) does. That is the safe side.
        let raw = std::fs::read_to_string(file).unwrap();
        let fns = functions(&code, &raw);
        let writers = writer_fns(&fns);
        for (name, body) in &fns {
            if !REGEN_SWITCHES.iter().any(|s| body.raw.contains(s)) {
                continue;
            }
            regen_fns += 1;
            for w in RAW_WRITES {
                if body.code.contains(w) {
                    violations.push(format!("{rel}: fn {name} calls {w}…)"));
                }
            }
            for w in &writers {
                if w != name && calls(&body.code, w) {
                    violations.push(format!(
                        "{rel}: fn {name} calls {w}(), which writes in place"
                    ));
                }
            }
        }
    }
    assert!(
        regen_fns >= 40,
        "precondition: the regen functions were found ({regen_fns})"
    );
    assert!(
        violations.is_empty(),
        "a regen path writes a file in place; use regen::write_golden (atomic, \
         skips equal bytes) instead:\n{}",
        violations.join("\n")
    );
}

/// ⟨TLS-199⟩ Every name Rust code may read from the environment that is not a
/// rewrite switch, grouped, one reason per group. Exact names only, except
/// `CARGO_BIN_EXE_*` (review r2): cargo makes those for each binary, read
/// with `env!` at build time, never a switch. A rewrite switch (a variable that makes a test write its expected
/// result) must be named `REGEN_*` or `REMINT_*`, the prefixes every gate clears
/// (`scripts/build-entry` `clear_rewrite_switches`), and be read at run time.
/// ⟨TLS-243⟩ A selector that narrows which expected results a test compares
/// (the removed `R2A_L3_SET=small`) belongs in no group: a gate run under it
/// passes on a sample. Delete it; the test compares everything.
const NOT_SWITCHES: &[(&[&str], &str)] = &[
    (
        &[
            "CARGO_MANIFEST_DIR",
            "CARGO_PKG_VERSION",
            "CARGO_TARGET_TMPDIR",
            "CARGO_BIN_EXE_*",
            "AL_SYNTAX_GRAMMAR_COMMIT",
            "AL_SYNTAX_GRAMMAR_DIR",
            "AL_CH_TELEMETRY_CONNECTION_STRING",
        ],
        "build-time facts from cargo or a build script (env!, option_env!)",
    ),
    (
        &["ALSEM_CDO_GOLDENS"],
        "TLS-449: where the private CDO goldens store is, not a rewrite switch",
    ),
    (
        &["BCAPPS"],
        "ENG-201: a checkout of Microsoft's source, read by an ignored test",
    ),
    (
        &[
            "PATH",
            "HOME",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "BASH_ENV",
            "GIT_DIR",
            "TREE_SITTER_AL_PATH",
        ],
        "the host: where tools, homes, caches, git and the grammar are",
    ),
    (
        &[
            "CDO_WS",
            "ENFORCE_CDO_WS",
            "DO_WS",
            "CDO_APP",
            "CDO_ANON_KEY",
        ],
        "the real workspace a test reads, whether its absence fails, and its anonymization key",
    ),
    (
        &[
            "ALCH_DEV_FINGERPRINT",
            "ALCH_DRIVER_VERSION_OVERRIDE",
            "ALCH_RELEASE",
            "ALSEM_BATCH_CLAIMS",
            "ALSEM_IR_CACHE",
            "ALSEM_IR_CACHE_DIR",
            "ALSEM_RECLAIM_COLLECT",
            "ALSEM_RELEASE_MIN",
            "AL_SEM_BASE_ADMIT_WAIT_MS",
            "AL_SEM_IMPACT_BASE_CACHE",
            "AL_SEM_IMPACT_ROOT_BATCH",
            "AL_SEM_REACH_WORKERS",
            "AL_SEM_UP_WALK_WINDOW",
        ],
        "product settings of the shipped binaries: version stamps, caches, workers, tuning",
    ),
    (
        &[
            "ALSEM_TEST_AFTER_PREFLIGHT",
            "ALSEM_TEST_DURING_SNAPSHOT",
            "ALSEM_TEST_GRAPH_COVERAGE_WARNING",
            "ALSEM_TEST_MOUNTINFO",
            "ALSEM_TEST_RECORD_FAILS",
            "ALSEM_TEST_STDOUT_IS_TERMINAL",
            "ALSEM_TEST_SUMMARIZE_DIAGNOSTIC",
            "ALSEM_TEST_WORKERS",
            "ALSEM_TEST_WORKER_DIES",
            "ALSEM_ENGINE_TEST_HOOK",
            "AL_SEM_L4_HOST_TEST_PANIC",
            "ALSEM_SLOT_TEST_SENTINEL_FOR",
        ],
        "test seams: make product code fail, wait or report on cue; they write no expected result",
    ),
    (
        &[
            "AL_SEM_BUILD_L4_PRINT_CHILD",
            "AL_SEM_SNAPSHOT_BASE_PRINT_CHILD",
            "AL_SEM_GIT_ENV_ISOLATION_CHILD",
            "ALSEM_IR_BATCH_CHILD",
            "ALSEM_IR_EAGER_CHILD",
            "ALSEM_IR_KEY_CHILD",
            "ALSEM_IR_KEY_HOLD",
            "ALSEM_IR_UNWIND_CHILD",
            "ISSUE30_CHILD_PROBE",
            "PERF_BOUNDS_WRITE_CHECK_JOBS",
            "TLS115_ENV_PROBE",
            "TLS135_LEAK_OUT",
            "TLS178_TEARDOWN_OUT",
        ],
        "a test's own child-process marker, or the temp file its child reports into; read only \
         by the child test (usually #[ignore]d), which returns unless it is set, never by the \
         parent, so an exported marker skips no assertion (TLS-243)",
    ),
    (
        &[
            "ALSEM_CONES_CENSUS",
            "ALSEM_D1_SCORING_CENSUS",
            "ALSEM_RETAINED_CENSUS",
            "ALSEM_SUMMARIES_CENSUS",
            "ALSEM_TXSPAN_CENSUS",
            "ALSEM_TXSPAN_ONCE",
            "ALSEM_UNCERTAINTY_CENSUS",
            "ALSEM_CONES_SCHEDULE_FILE",
            "ALSEM_TRACE_FILE",
            "ALSEM_SELECT_TIMING",
            "ALSEM_IMPACT_CDO_KEEP",
            "ALSEM_IMPACT_RENDER_MATRIX_OUT",
            "ALSEM_IMPACT_RENDER_MATRIX_ANSWERS",
            "L4_CANONICAL_DUMP",
            "TRANSPILED_OUT",
        ],
        "diagnostic output (stderr lines, a trace or a dump in a folder the caller names); nothing compares it",
    ),
    (
        &[
            "TRANSPILED_SYMBOLS",
            "TRANSPILED_CS_DIR",
            "PREPROC_ORACLE_DIR",
            "PACK_BENCH_WS",
            "ALSEM_IMPACT_CDO_SAVED",
        ],
        "inputs of a hand-run test or bench; unset, it skips",
    ),
    (
        &["ALSEM_TLS117_MINT"],
        "an #[ignore]d hand-run mint into a folder the caller names; no gate runs ignored tests",
    ),
];

/// Reads whose name is neither a literal nor a uniquely defined same-file
/// `const`, each reviewed: (file, the read as written with no spaces, how many
/// such reads the file has, what they read). A new read in that file with
/// another expression, or one more of the same, fails (review r2).
type NonLiteral = (&'static str, &'static str, usize, &'static str);
const NON_LITERAL_READS: &[NonLiteral] = &[
    (
        "src/bin/alsem.rs",
        "env::var_os(claim::ENV)",
        1,
        "ALSEM_BATCH_CLAIMS (src/engine/batch/claim.rs)",
    ),
    (
        "src/bin/mint-goldens.rs",
        "env::var(ANON_KEY_ENV)",
        1,
        "CDO_ANON_KEY (src/program/resolve/anon.rs)",
    ),
    (
        "tests/common/clean_env.rs",
        "env::var_os(k)",
        1,
        "PATH, HOME, TMPDIR, RUSTUP_HOME, CARGO_HOME",
    ),
    (
        "src/program/ir_cache/mod.rs",
        "env::var_os(k)",
        1,
        "ALSEM_IR_CACHE, _DIR, _REPORT, _VERIFY: product settings",
    ),
    (
        "src/engine/perf_trace.rs",
        "env::var(k)",
        1,
        "ALSEM_TRACE and ALSEM_TRACE_*: the trace settings",
    ),
    (
        "src/telemetry/consent.rs",
        "env::vars()",
        1,
        "every variable, for the telemetry consent check's own lookups; it decides no test's result",
    ),
    // Review r4 (sol): a const-named read in a file with a glob `use` (its
    // const is checked by hand: the name is the one defined in the file).
    (
        "src/engine/gate/version.rs",
        "env::var(OVERRIDE_ENV_VAR)",
        1,
        "ALCH_DRIVER_VERSION_OVERRIDE: a product setting",
    ),
    (
        "src/engine/l4/capability_cone.rs",
        "env::var_os(CHILD)",
        1,
        "AL_SEM_SNAPSHOT_BASE_PRINT_CHILD: a test's child marker",
    ),
    (
        "src/engine/l4/summary_runner.rs",
        "env::var_os(CHILD)",
        1,
        "AL_SEM_BUILD_L4_PRINT_CHILD: a test's child marker",
    ),
    (
        "src/program/resolve/anon.rs",
        "env::var(ANON_KEY_ENV)",
        1,
        "CDO_ANON_KEY: the anonymization key, read once by anon_key(); its tests call the pure \
         key_for(None) and read no environment (TLS-243)",
    ),
    (
        "tests/cli/ids_parent_baseline.rs",
        "env::var(MINT_ENV)",
        3,
        "REMINT_IDS_PARENT_BASELINE: a rewrite switch, read at run time (every gate clears it)",
    ),
];

fn not_a_switch(name: &str) -> bool {
    NOT_SWITCHES.iter().any(|(names, _)| {
        names.iter().any(|n| match n.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => *n == name,
        })
    })
}

#[derive(Clone, Copy, PartialEq)]
enum TokKind {
    Ident,
    Str,
    Punct,
}

/// One token of Rust source: an identifier, a whole string literal (quotes
/// included) or one punctuation character, with its byte offset.
struct Tok<'a> {
    kind: TokKind,
    text: &'a str,
    at: usize,
}

/// The tokens of `src`, read from `code` (= `strip_comments_and_strings(src)`,
/// same offsets), so comments and whitespace between tokens are gone and a
/// string's contents cannot be mistaken for code.
fn tokens<'a>(code: &str, src: &'a str) -> Vec<Tok<'a>> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let at = i;
        let kind = if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        } else if is_ident(b[i]) {
            while i < b.len() && is_ident(b[i]) {
                i += 1;
            }
            TokKind::Ident
        } else if b[i] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += 1;
            }
            i = (i + 1).min(b.len());
            TokKind::Str
        } else {
            i += code[i..].chars().next().map_or(1, char::len_utf8);
            TokKind::Punct
        };
        out.push(Tok {
            kind,
            text: &src[at..i],
            at,
        });
    }
    out
}

/// Tokens written back with no spaces, except between two identifiers.
fn show(ts: &[Tok]) -> String {
    let mut s = String::new();
    for (j, t) in ts.iter().enumerate() {
        if j > 0 && t.kind == TokKind::Ident && ts[j - 1].kind == TokKind::Ident {
            s.push(' ');
        }
        s.push_str(t.text);
    }
    s
}

/// The index of the bracket that closes the one at `open`.
fn close_of(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (j, x) in t.iter().enumerate().skip(open) {
        match (x.kind, x.text) {
            (TokKind::Punct, "(" | "[" | "{") => depth += 1,
            (TokKind::Punct, ")" | "]" | "}") => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

fn unquote(lit: &str) -> &str {
    lit.strip_prefix('"')
        .and_then(|l| l.strip_suffix('"'))
        .unwrap_or(lit)
}

/// The readers of `std::env`.
const ENV_READERS: [&str; 4] = ["var", "var_os", "vars", "vars_os"];

/// Every environment read in `src` (one file, `rel` its path) that is not
/// classified, in source order. On tokens (comments and spacing do not count),
/// EVERY mention is a read: `env::var`, `env::var_os`, `env::vars`,
/// `env::vars_os` (run time), and `env!`, `option_env!` with any bracket
/// (compile time). The name is the literal in the brackets, or a `const` the
/// file defines exactly once as a `&str` literal; anything else (another
/// argument, no brackets, a const defined twice or also named in a `use`)
/// cannot be classified, unless
/// `listed` names the file, the read as written and how many such reads it has.
/// A `use` may name `env` only whole and unrenamed (`use std::env;`,
/// `use std::{env, fs};`); importing from it (`std::env::var`,
/// `std::env::{self as e}`) or renaming it (`as`) is refused: a read through
/// it is not seen. A `REGEN_*`/`REMINT_*` name passes only at run time (a compile-time
/// switch is baked in; no gate can clear it); any other name must be in
/// [`NOT_SWITCHES`].
fn unclassified_env_reads(rel: &str, src: &str, listed: &[NonLiteral]) -> Vec<String> {
    let code = strip_comments_and_strings(src);
    let t = tokens(&code, src);
    let is =
        |k: usize, kind: TokKind, s: &str| t.get(k).is_some_and(|x| x.kind == kind && x.text == s);
    let id = |k: usize, s: &str| is(k, TokKind::Ident, s);
    let p = |k: usize, s: &str| is(k, TokKind::Punct, s);

    // Every `const NAME` of the file, with its value when it is a `&str` literal;
    // every name a `use` brings in counts as one more, valueless definition (it
    // may be another module's const of that name: review r3, Fable). A glob
    // `use ...::*` may bring in any name, so in its file no const resolves
    // (review r4, sol).
    let mut consts: BTreeMap<&str, Vec<Option<&str>>> = BTreeMap::new();
    let mut glob = false;
    for k in 0..t.len() {
        if id(k, "use") {
            let end = (k..t.len()).find(|&e| p(e, ";")).unwrap_or(t.len());
            glob |= t[k + 1..end].iter().any(|x| x.text == "*");
            for x in t[k + 1..end].iter().filter(|x| x.kind == TokKind::Ident) {
                consts.entry(x.text).or_default().push(None);
            }
            continue;
        }
        if !id(k, "const") || t.get(k + 1).is_none_or(|x| x.kind != TokKind::Ident) {
            continue;
        }
        let mut j = k + 2;
        let mut value = None;
        if p(j, ":") && p(j + 1, "&") {
            j += 2;
            if p(j, "'") && id(j + 1, "static") {
                j += 2;
            }
            if id(j, "str") && p(j + 1, "=") && t.get(j + 2).is_some_and(|x| x.kind == TokKind::Str)
            {
                value = Some(unquote(t[j + 2].text));
            }
        }
        consts.entry(t[k + 1].text).or_default().push(value);
    }

    let mut out = Vec::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut k = 0;
    while k < t.len() {
        if id(k, "use") {
            let end = (k..t.len()).find(|&e| p(e, ";")).unwrap_or(t.len());
            let stmt = &t[k..end];
            // `env` followed by anything (`::`, `as`) imports from it or renames it.
            let imports_from_env = stmt.iter().enumerate().any(|(j, x)| {
                x.kind == TokKind::Ident
                    && x.text == "env"
                    && !matches!(
                        stmt.get(j + 1).map(|y| y.text),
                        None | Some(",") | Some("}")
                    )
            });
            if imports_from_env {
                out.push((
                    t[k].at,
                    format!(
                        "{rel}: {}: an import from std::env or a rename of it (forbidden)",
                        show(stmt)
                    ),
                ));
            }
            k = end + 1;
            continue;
        }
        let (open, compile_time, brackets) = if id(k, "env")
            && p(k + 1, ":")
            && p(k + 2, ":")
            && t.get(k + 3)
                .is_some_and(|x| x.kind == TokKind::Ident && ENV_READERS.contains(&x.text))
        {
            (k + 4, false, &["("][..])
        } else if (id(k, "env") || id(k, "option_env")) && p(k + 1, "!") {
            (k + 2, true, &["(", "[", "{"][..])
        } else if id(k, "option_env") {
            (k + 1, true, &[][..])
        } else {
            k += 1;
            continue;
        };
        let close = t
            .get(open)
            .filter(|x| x.kind == TokKind::Punct && brackets.contains(&x.text))
            .and_then(|_| close_of(&t, open));
        let Some(close) = close else {
            out.push((
                t[k].at,
                format!(
                    "{rel}: {}: cannot classify the name",
                    show(&t[k..open.min(t.len())])
                ),
            ));
            k = open;
            continue;
        };
        let expr = show(&t[k..=close]);
        // The value of the const the file defines once, if the argument is one.
        let local = match &t[open + 1..close] {
            [a] if a.kind == TokKind::Ident => match consts.get(a.text).map(Vec::as_slice) {
                Some([Some(v)]) => Some(*v),
                _ => None,
            },
            _ => None,
        };
        let name = match &t[open + 1..close] {
            [a] if a.kind == TokKind::Str => Some(unquote(a.text)),
            [a, comma, ..] if compile_time && a.kind == TokKind::Str && comma.text == "," => {
                Some(unquote(a.text))
            }
            [_] if !glob => local,
            _ => None,
        };
        let name = match name {
            Some(name) => name,
            None => {
                *seen.entry(expr.clone()).or_default() += 1;
                if !listed.iter().any(|(f, e, _, _)| *f == rel && *e == expr) {
                    out.push((t[k].at, format!("{rel}: {expr}: cannot classify the name")));
                    k = close + 1;
                    continue;
                }
                // A listed read of the file's own const is still judged by its value.
                match local {
                    Some(v) => v,
                    None => {
                        k = close + 1;
                        continue;
                    }
                }
            }
        };
        let switch = name.starts_with("REGEN_") || name.starts_with("REMINT_");
        if switch && compile_time {
            out.push((
                t[k].at,
                format!("{rel}: {name}: a rewrite switch read at compile time"),
            ));
        } else if !switch && !not_a_switch(name) {
            out.push((t[k].at, format!("{rel}: {name}: not classified")));
        }
        k = close + 1;
    }
    for (f, e, n, _) in listed {
        let got = seen.get(*e).copied().unwrap_or(0);
        if *f == rel && got != *n {
            out.push((
                usize::MAX,
                format!("{rel}: {e}: {got} reads, NON_LITERAL_READS lists {n}"),
            ));
        }
    }
    out.sort();
    out.into_iter().map(|(_, m)| m).collect()
}

/// ⟨TLS-199⟩ Every environment read in Rust code (`src/`, `tests/`, `crates/`,
/// `benches/`, the root `build.rs`) is classified, as `scripts/gate-env`
/// classifies the scripts'. A rewrite switch must be named `REGEN_*`/`REMINT_*`
/// (every gate clears those) and be read at run time; anything else must be in
/// [`NOT_SWITCHES`]. So a new switch cannot escape the gates by its name,
/// wherever it is read (a helper, a macro, a raw write). Hand-stated first on a
/// literal snippet, one line per form: the forbidden imports, an unclassified
/// literal, a const alias, a compile-time switch (also in braces), a
/// non-literal name, a comment inside the call, a parenthesised path, `vars()`,
/// a const defined twice, and a listed read made once more than its count; a
/// run-time switch and classified names are not reported. (The first run of
/// the rule found `IDS_PARENT_BASELINE_MINT`, now `REMINT_IDS_PARENT_BASELINE`.)
#[test]
fn every_env_read_is_a_switch_or_classified() {
    let snippet = r#"
const K: &str = "BLESS_IT";
const J: &str = "PATH";
use std::env;
use std::{env, fs};
use std::env::var;
use std::env as e;
use std::env::{self as e};
use std::{env as e2};
fn a() { let _ = std::env::var("UPDATE_EXPECTED"); }
fn b() { let _ = std::env::var_os(K); }
fn c() { let _ = option_env!("REGEN_X"); }
fn d() { let _ = std::env::var(name()); }
fn e() { let _ = (std::env::var_os("REMINT_X"), std::env::var("PATH"), env!("CARGO_MANIFEST_DIR")); }
fn f() { let _ = env! { "REGEN_Y" }; }
fn g() { let _ = std::env::var /* a comment */ ("UPDATE_GOLDEN"); }
fn h() { let _ = (std::env::var)("PATH"); }
fn i() { let _ = std::env::vars(); }
fn j(k: &str) { let _ = (std::env::var(k), std::env::var(k)); }
mod m { const J: &str = "UPDATE_EXPECTED"; fn n() { let _ = std::env::var(J); } }
const F: &str = "PATH";
mod o { use crate::x::F; fn p() { let _ = std::env::var(F); } }
"#;
    let listed: &[NonLiteral] = &[("snippet", "env::var(k)", 1, "a listed read")];
    assert_eq!(
        unclassified_env_reads("snippet", snippet, listed),
        [
            "snippet: use std::env::var: an import from std::env or a rename of it (forbidden)",
            "snippet: use std::env as e: an import from std::env or a rename of it (forbidden)",
            "snippet: use std::env::{self as e}: an import from std::env or a rename of it (forbidden)",
            "snippet: use std::{env as e2}: an import from std::env or a rename of it (forbidden)",
            "snippet: UPDATE_EXPECTED: not classified",
            "snippet: BLESS_IT: not classified",
            "snippet: REGEN_X: a rewrite switch read at compile time",
            "snippet: env::var(name()): cannot classify the name",
            "snippet: REGEN_Y: a rewrite switch read at compile time",
            "snippet: UPDATE_GOLDEN: not classified",
            "snippet: env::var: cannot classify the name",
            "snippet: env::vars(): cannot classify the name",
            "snippet: env::var(J): cannot classify the name",
            "snippet: env::var(F): cannot classify the name",
            "snippet: env::var(k): 2 reads, NON_LITERAL_READS lists 1",
        ]
    );
    // A glob `use` may bring in another `K` (review r4, sol): in its file a
    // const-named read cannot be classified unless listed; listed, it is still
    // judged by the file's own value.
    let glob = r#"
const K: &str = "PATH";
mod m { use crate::s::*; fn f() { let _ = std::env::var(K); } }
"#;
    assert_eq!(
        unclassified_env_reads("glob", glob, &[]),
        ["glob: env::var(K): cannot classify the name"]
    );
    let listed: &[NonLiteral] = &[("glob", "env::var(K)", 1, "a listed read")];
    assert_eq!(
        unclassified_env_reads("glob", &glob.replace("PATH", "BLESS_IT"), listed),
        ["glob: BLESS_IT: not classified"]
    );

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("build.rs")];
    for dir in ["src", "tests", "crates", "benches"] {
        collect_rs(&root.join(dir), &mut files);
    }
    assert!(
        files.len() > 300,
        "precondition: the sources were found ({})",
        files.len()
    );
    let mut found = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        found.extend(unclassified_env_reads(
            &rel,
            &std::fs::read_to_string(file).unwrap(),
            NON_LITERAL_READS,
        ));
    }
    assert!(
        found.is_empty(),
        "an environment read is not classified: name a rewrite switch REGEN_* or REMINT_* \
         (read at run time), or add the name to NOT_SWITCHES with why:\n{}",
        found.join("\n")
    );
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

struct Body {
    /// The body with comments and string literals blanked out.
    code: String,
    /// The same byte range of the original text (string literals kept, so an
    /// env-var name in `std::env::var("…")` is seen).
    raw: String,
}

/// `fn name` → its body (from the first `{` after the name to its matching `}`).
/// Two functions of one name in one file (in different modules) are merged.
fn functions(code: &str, raw: &str) -> BTreeMap<String, Body> {
    let bytes = code.as_bytes();
    let mut out: BTreeMap<String, Body> = BTreeMap::new();
    let mut i = 0;
    while let Some(at) = code[i..].find("fn ") {
        let start = i + at;
        i = start + 3;
        if start > 0 && is_ident(bytes[start - 1]) {
            continue;
        }
        let name: String = code[i..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        // The body opens at the first `{` not inside the signature's parens or
        // generics; a `;` first means a declaration without a body.
        let mut j = i + name.len();
        let mut depth = 0i32;
        let open = loop {
            if j >= bytes.len() {
                break None;
            }
            match bytes[j] {
                b'(' | b'<' | b'[' => depth += 1,
                b')' | b'>' | b']' => depth -= 1,
                b'{' if depth <= 0 => break Some(j),
                b';' if depth <= 0 => break None,
                _ => {}
            }
            j += 1;
        };
        let Some(open) = open else { continue };
        let mut depth = 0i32;
        let mut end = open;
        for (k, &c) in bytes.iter().enumerate().skip(open) {
            match c {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = k;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = out.entry(name).or_insert(Body {
            code: String::new(),
            raw: String::new(),
        });
        body.code.push_str(&code[open..=end]);
        body.raw.push_str(&raw[open..=end]);
    }
    out
}

/// The functions that write in place: a raw write in the body, or a call to
/// another such function of the same file (to a fixed point).
fn writer_fns(fns: &BTreeMap<String, Body>) -> BTreeSet<String> {
    let mut writers: BTreeSet<String> = fns
        .iter()
        .filter(|(_, b)| RAW_WRITES.iter().any(|w| b.code.contains(w)))
        .map(|(n, _)| n.clone())
        .collect();
    loop {
        let more: Vec<String> = fns
            .iter()
            .filter(|(n, _)| !writers.contains(*n))
            .filter(|(_, b)| writers.iter().any(|w| calls(&b.code, w)))
            .map(|(n, _)| n.clone())
            .collect();
        if more.is_empty() {
            return writers;
        }
        writers.extend(more);
    }
}

/// `code` calls `name(` as a free function (not a method `.name(` nor a path
/// `x::name(`, which names another module's function).
fn calls(code: &str, name: &str) -> bool {
    let needle = format!("{name}(");
    let bytes = code.as_bytes();
    code.match_indices(&needle).any(|(at, _)| {
        at == 0 || {
            let before = bytes[at - 1];
            !is_ident(before) && before != b'.' && before != b':'
        }
    })
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `src` with comments and the contents of string and char literals replaced by
/// spaces (newlines kept), so braces and tokens in them are not seen. Byte
/// offsets are preserved, so a range of the result is the same range of `src`.
fn strip_comments_and_strings(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for c in &mut out[from..to.min(b.len())] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = src[i..].find('\n').map_or(b.len(), |e| i + e);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                blank(&mut out, i, end);
                i = end;
            }
            b'r' if (b.get(i + 1) == Some(&b'"') || b.get(i + 1) == Some(&b'#'))
                && (i == 0 || !is_ident(b[i - 1]) || b[i - 1] == b'b') =>
            {
                let hashes = b[i + 1..].iter().take_while(|&&c| c == b'#').count();
                if b.get(i + 1 + hashes) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let close = format!("\"{}", "#".repeat(hashes));
                let body = i + 2 + hashes;
                let end = src[body..]
                    .find(&close)
                    .map_or(b.len(), |e| body + e + close.len());
                blank(&mut out, body, end - close.len());
                i = end;
            }
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                blank(&mut out, i + 1, j);
                i = j + 1;
            }
            b'\'' => {
                // A char literal (`'x'`, `'\n'`, `'\u{7b}'`); otherwise a lifetime.
                let end = if b.get(i + 1) == Some(&b'\\') {
                    src[i + 2..].find('\'').map(|e| i + 2 + e)
                } else {
                    let len = src[i + 1..].chars().next().map_or(1, char::len_utf8);
                    (b.get(i + 1 + len) == Some(&b'\'')).then_some(i + 1 + len)
                };
                match end {
                    Some(end) => {
                        blank(&mut out, i + 1, end);
                        i = end + 1;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out)
        .expect("blanking keeps UTF-8 (multi-byte chars only inside blanked spans or untouched)")
}
