//! ⟨TLS-232⟩ `scripts/cdo-gate --skip-proven`: a test phase is skipped when a
//! pass record proves it (identical hashed executables, repo inputs and
//! context; design /work/.al-sem/tools-notes/tls232/design.md, section 10 lists
//! each row and its red proof, the plan beside it maps them to the tests here).
//!
//! Each test runs a COPY of cdo-gate (and the scripts it runs) in a throwaway
//! repository with stub `cargo`, `rustc`, `cc` and `stat` first on PATH, a
//! grammar repository (`TREE_SITTER_AL_PATH`), a CDO workspace repository and
//! a pass-record folder of its own ([`Fx`]). The stub `cargo` answers the
//! build, the `--message-format=json` listing (stub executables copied into
//! `<checkout>/target/cdo/deps/`) and every test phase, and logs each call.
//! Every run is `--no-speed` (the speed phase has its own skip rule).
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const PHASES: [&str; 6] = [
    "program_resolve_harness",
    "lsp",
    "l4_summary_differential",
    "lib_cdo",
    "output_cdo",
    "output_cdo_impact",
];
const OUTPUT: [&str; 2] = ["output_cdo", "output_cdo_impact"];
const NOT_OUTPUT: [&str; 4] = [
    "program_resolve_harness",
    "lsp",
    "l4_summary_differential",
    "lib_cdo",
];
/// cdo-gate and what it runs (copied into each throwaway repository).
const SCRIPTS: [&str; 13] = [
    "board",
    "cdo-gate",
    "phase-limits",
    "cdo-slot",
    "awake-clock",
    "mem-floor",
    "build-entry",
    "target_heal.py",
    "require-rttime",
    "cdo-speed",
    "host-suspended",
    "suspend_log.py",
    "ir-cache-report-check",
];
/// One file per inert entry of section 2.
const INERT: [&str; 9] = [
    "docs/x.md",
    "CHANGELOG.md",
    ".claude/x",
    ".kraken/x",
    ".github/x",
    ".agent/x",
    ".config/nextest.toml",
    "tests/tooling/x.rs",
    "scripts/x",
];
/// The stub executables: (file under `stub/exe`, cargo target name, kind).
const EXES: [(&str, &str, &str); 8] = [
    ("alsem", "alsem", "bin"),
    ("aldump", "aldump", "bin"),
    ("al-call-hierarchy", "al-call-hierarchy", "bin"),
    ("cli", "cli", "test"),
    ("lsp", "lsp", "test"),
    ("program_resolve_harness", "program_resolve_harness", "test"),
    ("l4_summary_differential", "l4_summary_differential", "test"),
    ("lib", "al_sem", "lib"),
];

/// The stub `cargo`. `STUB_DO` (shell) runs in every call whose arguments hold
/// `STUB_ON`; `STUB_FAIL` (an argument text) fails the calls holding it, after
/// a suspend line in `CDO_SLEEP_LOG` when `STUB_SLEEP_LINE` is set;
/// `STUB_NOT_FRESH` lists the artifacts as not fresh; every test call prints a
/// `test <name> ... ok` line for each test it counts: `t::1`.. `t::5` for an `--exact`
/// call (lib_cdo's long tests), else `STUB_TESTS`' names or `t::1 t::2`; `STUB_CLI_NAME` names the
/// listed `cli` executable (default `cli-old`). The IR folder a call is given
/// is logged with its entry count, and the call adds an entry. `STUB_AT_BUILD` (shell)
/// runs in the test build, `STUB_AT_RECHECK` in a fixture's second listing: its first
/// run's end check, after every phase. ⟨TLS-524⟩ `STUB_FRESH_RC` is the exit code of a phase's
/// own build (its output goes to `<phase>.fresh`); `notes` has each call with `+` when an
/// in-flight record lay in the build folder, else `-`.
const CARGO: &str = r#"#!/bin/sh
fx="$STUB_FX"
# A workspace root, as real cargo finds it from a folder inside (`STUB_TOP`).
[ -z "$STUB_TOP" ] || cd "$STUB_TOP"
# TLS-308: the build folder check asks cargo for its target dir: the checkout's own.
case " $* " in *' metadata '*) printf '{"target_directory":"%s/target"}\n' "$PWD"; exit 0 ;; esac
echo "$*" >> "$fx/calls"
noted=-; [ -z "$(ls "$PWD/target/cdo/.heal-inflight" 2>/dev/null)" ] || noted=+
echo "$noted $*" >> "$fx/notes"
case " $* " in
*' --message-format=json '*)
  [ ! -e "$fx/listed" ] || eval "$STUB_AT_RECHECK"; : > "$fx/listed"
  d="$PWD/target/cdo/deps"; mkdir -p "$d"
  fresh=true; [ -z "$STUB_NOT_FRESH" ] || fresh=false
  for spec in __EXES__; do
    f=${spec%%:*}; rest=${spec#*:}; name=${rest%%:*}; kind=${rest#*:}
    out="$d/$f-stub"; [ "$f" != cli ] || out="$d/${STUB_CLI_NAME:-cli-old}"
    cp "$fx/stub/exe/$f" "$out"
    printf '{"reason":"compiler-artifact","target":{"kind":["%s"],"name":"%s"},"fresh":%s,"executable":"%s"}\n' "$kind" "$name" "$fresh" "$out"
  done
  printf '{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"dep"},"fresh":%s,"executable":null}\n' "$fresh"
  printf '{"reason":"build-finished","success":true}\n'
  exit 0 ;;
*' --no-run '*)
  case "$(readlink /proc/$$/fd/1)" in *.fresh) exit "${STUB_FRESH_RC:-0}" ;; esac
  eval "$STUB_AT_BUILD"; exit 0 ;;
*' --list '*) exit 0 ;;
esac
if [ -n "$STUB_DO" ]; then case " $* " in *"$STUB_ON"*) eval "$STUB_DO" ;; esac; fi
if [ -n "$ALSEM_IR_CACHE_DIR" ]; then
  echo "IR $ALSEM_IR_CACHE_DIR $(ls -A "$ALSEM_IR_CACHE_DIR" | wc -l)" >> "$fx/calls"
  : > "$ALSEM_IR_CACHE_DIR/entry-$$"
fi
if [ -n "$ALSEM_IR_CACHE_REPORT" ]; then
  echo '{"event":"start","pid":7}' >> "$ALSEM_IR_CACHE_REPORT"
  echo '{"event":"end","pid":7,"counters":{"eligible_files":3,"published_packages":1,"disk_hits":2,"verified_hits":2}}' >> "$ALSEM_IR_CACHE_REPORT"
fi
case " $* " in *' --exact '*) names="t::1 t::2 t::3 t::4 t::5" ;; *) names=${STUB_TESTS:-t::1 t::2} ;; esac
n=0; for t in $names; do echo "test $t ... ok"; n=$((n + 1)); done
if [ -n "$STUB_FAIL" ]; then case " $* " in *"$STUB_FAIL"*)
  if [ -n "$STUB_SLEEP_LINE" ]; then t=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    printf '{"suspended":"%s","resumed":"%s","seconds":0,"kind":"suspend"}\n' "$t" "$t" >> "$CDO_SLEEP_LOG"; fi
  echo 'test t::failing ... FAILED'
  echo "test result: FAILED. $n passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s"; exit 101 ;;
esac; fi
echo "test result: ok. $n passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s"
"#;

/// The stub `alsem` (the listing's `bin:alsem`, which the IR warm-up runs).
const ALSEM: &str = "#!/bin/sh\necho \"alsem $* IR=$ALSEM_IR_CACHE_DIR\" >> \"$STUB_FX/calls\"\n\
                     [ -z \"$ALSEM_IR_CACHE_DIR\" ] || : > \"$ALSEM_IR_CACHE_DIR/warm\"\n";

/// A throwaway checkout, grammar, CDO workspace and stub tools (module doc).
struct Fx {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        crate::cdo_slot::teardown_slot(&self.root.join("slot"));
    }
}

/// One gate run: its exit and its stdout + stderr.
struct Run {
    code: Option<i32>,
    text: String,
}

impl Run {
    /// The phases the summary names `skipped`, in summary order.
    fn skipped(&self) -> Vec<String> {
        self.text
            .lines()
            .filter_map(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                (w.len() > 2 && w[0] == "cdo-gate:" && w[2] == "skipped").then(|| w[1].to_string())
            })
            .collect()
    }
    /// Why `phase` ran under --skip-proven (its summary line), if it did.
    fn why(&self, phase: &str) -> Option<String> {
        let head = format!("cdo-gate:   {phase} ran under --skip-proven: ");
        self.text
            .lines()
            .find_map(|l| l.strip_prefix(&head).map(str::to_string))
    }
    /// The run's logs folder.
    fn logs(&self) -> PathBuf {
        PathBuf::from(
            self.text
                .lines()
                .find_map(|l| l.strip_prefix("cdo-gate: logs in "))
                .unwrap_or_else(|| panic!("no logs line: {}", self.text)),
        )
    }
    fn ok(self) -> Run {
        assert_eq!(self.code, Some(0), "{}", self.text);
        self
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn exe(path: &Path, text: &str) {
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn append(path: &Path, text: &str) {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

/// `name` on PATH outside `skip` (the real tool a stub hands over to).
fn real(name: &str, skip: &Path) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|d| d != skip)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {name} on PATH"))
}

fn commit(dir: &Path, msg: &str) {
    crate::git::run(dir, &["add", "-A"]);
    crate::git::run(dir, &["commit", "-qm", msg]);
}

impl Fx {
    fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("repo");
        // ⟨TLS-349⟩ With cdo-slot, its whole compared set.
        let set = crate::cdo_slot::slot_files();
        for s in SCRIPTS.into_iter().chain(set.iter().map(String::as_str)) {
            let from = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("scripts")
                .join(s);
            std::fs::create_dir_all(repo.join("scripts")).unwrap();
            std::fs::copy(from, repo.join("scripts").join(s)).unwrap();
        }
        write(&repo.join(".gitignore"), "/target/\n*.log\n");
        write(&repo.join("src/x.rs"), "fn x() {}\n");
        write(&repo.join("tests/fixtures/x"), "a\n");
        for f in INERT {
            write(&repo.join(f), "one\n");
        }
        crate::git::run(&repo, &["init", "-q", "-b", "master"]);
        commit(&repo, "base");

        let grammar = root.join("grammar");
        write(&grammar.join("grammar.js"), "v1\n");
        crate::git::run(&grammar, &["init", "-q", "-b", "main"]);
        commit(&grammar, "v1");

        let cdo = root.join("cdo");
        write(&cdo.join(".gitignore"), ".alpackages/\nignored.al\n");
        write(&cdo.join("Cloud/x.al"), "codeunit 50100 X {}\n");
        write(&cdo.join("Cloud/.alpackages/a.app"), "app v1\n");
        crate::git::run(&cdo, &["init", "-q", "-b", "main"]);
        commit(&cdo, "ws");

        let bin = root.join("stub/bin");
        let specs: Vec<String> = EXES
            .iter()
            .map(|(f, n, k)| format!("{f}:{n}:{k}"))
            .collect();
        exe(
            &bin.join("cargo"),
            &CARGO.replace("__EXES__", &specs.join(" ")),
        );
        exe(
            &bin.join("rustc"),
            "#!/bin/sh\n[ \"$*\" = -vV ] || exit 1\n\
             printf 'rustc 1.0.0\\nbinary: rustc\\ncommit-hash: %s\\nhost: %s\\n' \"${STUB_RUSTC:-aaaa}\" \
             \"${STUB_HOST:-x86_64-unknown-linux-gnu}\"\n",
        );
        exe(
            &bin.join("cc"),
            "#!/bin/sh\necho \"${STUB_CC:-stub cc 1.0}\"\n",
        );
        exe(
            &bin.join("stat"),
            &format!(
                "#!/bin/sh\nif [ \"$1\" = -f ] && [ -n \"$STUB_FS\" ]; then\n\
                 case \"$*\" in *cdo-gate-logs*) echo \"$STUB_FS\"; exit 0 ;; esac; fi\n\
                 exec '{}' \"$@\"\n",
                real("stat", &bin).display()
            ),
        );
        for (f, _, _) in EXES {
            if f == "alsem" {
                exe(&root.join("stub/exe/alsem"), ALSEM);
            } else {
                exe(&root.join("stub/exe").join(f), &format!("stub {f} v1\n"));
            }
        }
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("cargo-home")).unwrap();
        Fx { _dir: dir, root }
    }
    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }
    fn grammar(&self) -> PathBuf {
        self.root.join("grammar")
    }
    fn cdo(&self) -> PathBuf {
        self.root.join("cdo")
    }
    fn pass(&self) -> PathBuf {
        self.root.join("pass")
    }
    /// The gate in checkout `cwd` (its own copy of cdo-gate), `--no-speed`,
    /// `args`, the workspace last, with `env` on top of the fixture's.
    fn run_in(&self, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
        self.run_ws(cwd, &self.cdo().join("Cloud"), args, env)
    }
    /// [`Fx::run_in`] with the workspace path `ws`.
    fn run_ws(&self, cwd: &Path, ws: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
        let all: Vec<&str> = ["--no-speed"].iter().chain(args).copied().collect();
        self.run_on(None, cwd, ws, &all, env)
    }
    /// The gate with exactly `args`, on a host whose `uname -m` says `machine` if given.
    fn run_on(
        &self,
        machine: Option<&str>,
        cwd: &Path,
        ws: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Run {
        // A checkout's own copy; from a folder inside one (no scripts/ there), the
        // fixture checkout's.
        let script = match cwd.join("scripts/cdo-gate") {
            s if s.exists() => s,
            _ => self.repo().join("scripts/cdo-gate"),
        };
        let mut cmd = crate::clean_env::command("bash");
        cmd.current_dir(cwd)
            .arg(script)
            .args(args)
            .arg(ws)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.root.join("stub/bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("HOME", self.root.join("home"))
            .env("CARGO_HOME", self.root.join("cargo-home"))
            .env("TREE_SITTER_AL_PATH", self.grammar())
            .env("CDO_PASS_DIR", self.pass())
            .env("CDO_PRESUBMIT_DIR", self.root.join("presubmit"))
            .env("CDO_SLOT_DIR", self.root.join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("STUB_FX", &self.root)
            // ⟨TLS-308⟩ No CARGO_TARGET_DIR (cdo-gate records no pass under
            // one): its target is the checkout's own, which the stub names.
            .env_remove("CARGO_TARGET_DIR");
        for (k, v) in env {
            cmd.env(k, v);
        }
        if let Some(m) = machine {
            crate::on_host(&mut cmd, m);
        }
        let out = cmd.output().expect("spawn bash scripts/cdo-gate");
        Run {
            code: out.status.code(),
            text: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        }
    }
    fn gate(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        self.run_in(&self.repo(), args, env)
    }
    /// A full run that must record every phase.
    fn record(&self) {
        let r = self.gate(&[], &[]).ok();
        assert!(
            r.text.contains(": 6 phase(s)"),
            "a clean run records: {}",
            r.text
        );
    }
    /// `--skip-proven`, which must exit 0.
    fn skip(&self, env: &[(&str, &str)]) -> Run {
        self.gate(&["--skip-proven"], env).ok()
    }
    /// Appends to a checkout file and commits.
    fn edit(&self, rel: &str, text: &str) {
        append(&self.repo().join(rel), text);
        commit(&self.repo(), rel);
    }
    /// A stub executable's bytes.
    fn set_exe(&self, name: &str, text: &str) {
        exe(&self.root.join("stub/exe").join(name), text);
    }
    /// Every pass record, path and content (a run that must record nothing
    /// leaves this unchanged).
    fn records(&self) -> Vec<(PathBuf, String)> {
        let mut out = vec![];
        for phase in PHASES {
            if let Ok(dir) = std::fs::read_dir(self.pass().join("bins").join(phase)) {
                for e in dir {
                    let p = e.unwrap().path();
                    out.push((p.clone(), std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }
    /// The one record of `phase` (its file).
    fn record_of(&self, phase: &str) -> PathBuf {
        let files: Vec<PathBuf> = std::fs::read_dir(self.pass().join("bins").join(phase))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        files[0].clone()
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }
    fn reset_calls(&self) {
        let _ = std::fs::remove_file(self.root.join("calls"));
    }
}

fn all() -> Vec<String> {
    PHASES.iter().map(|p| p.to_string()).collect()
}

fn of(phases: &[&str]) -> Vec<String> {
    phases.iter().map(|p| p.to_string()).collect()
}

/// Section 10: re-run skips; an edit inside an existing inert file skips, one
/// sub-case per inert entry; an added inert file runs; no flag, no skip; the
/// chain keeps the real run's time.
///
/// Planned proofs (one Edit each in scripts/cdo-gate, `cargo test --test
/// tooling skip_proven::rerun_skips`, reverted): `pass_read` returning 1 at
/// once -> the re-run skips nothing (red); one entry taken out of `pass_in`'s
/// inert regex (e.g. `\.kraken`) -> that sub-case runs every phase (red);
/// `pass_in` printing only content lines (names dropped) -> the added file
/// skips (red); `skip_proven=1` by default -> the no-flag run skips (red);
/// `pass_record` writing today's time for a skip -> the chain's time moves
/// (red).
#[test]
fn rerun_skips_and_inert_edits_skip() {
    let fx = Fx::new();
    // No flag and no record yet: everything runs, and is recorded.
    fx.record();
    let r = fx.skip(&[]);
    assert_eq!(r.skipped(), all(), "{}", r.text);
    assert!(
        r.text.contains(
            "cdo-gate: PASS (behaviour only: SPEED AND MEMORY NOT CHECKED; skipped as proven: \
             program_resolve_harness, lsp, l4_summary_differential, lib_cdo, output_cdo, output_cdo_impact)"
        ),
        "{}",
        r.text
    );
    // No flag: nothing skipped, records or not. It is a real run, so the chain
    // below rests on its time.
    let r = fx.gate(&[], &[]).ok();
    assert!(r.skipped().is_empty(), "{}", r.text);
    // `time=<t> tree=<tree> run=<logs> ` of the real run: a skip copies all
    // three (Fable code review r1 P3-1: the tree too).
    let real_of = |f: &Path| {
        std::fs::read_to_string(f)
            .unwrap()
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ")
            + " "
    };
    let real_run = real_of(&fx.record_of("lib_cdo"));
    for (n, f) in INERT.iter().enumerate() {
        fx.edit(f, "two\n");
        let r = fx.skip(&[]);
        assert_eq!(r.skipped(), all(), "an edit inside {f}: {}", r.text);
        // The chain: skipped again and again, the record keeps the real run.
        let rec = std::fs::read_to_string(fx.record_of("lib_cdo")).unwrap();
        assert!(
            rec.starts_with(&real_run)
                && rec
                    .lines()
                    .next()
                    .unwrap()
                    .ends_with(&format!(" via=skip chain={}", n + 1)),
            "{rec}"
        );
    }
    assert!(
        fx.skip(&[])
            .text
            .contains(&format!(" (via {} skips)", INERT.len())),
        "the summary names the chain"
    );
    // An added inert file changes the path list: every phase runs.
    write(&fx.repo().join("docs/new.md"), "new\n");
    commit(&fx.repo(), "new doc");
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    for p in PHASES {
        // ⟨TLS-376⟩ The part named, with its count: an inert path keyed by name only.
        let why = r.why(p).unwrap_or_default();
        assert!(
            // (Against the newest record: the inert edits above are counted too.)
            why.starts_with("differs: inputs (tree ")
                && why.contains(": 0 of ")
                && why.ends_with(" changed path(s) keyed by content)"),
            "{p}: {}",
            r.text
        );
    }
    // A renamed inert file (same count, same content) changes the path list
    // too. Proof (2026-12-04): the names dropped from pass_in's inert lines ->
    // this run skips (red). That break leaves the added file above red only
    // through the line count, so this case is the names' own guard.
    crate::git::run(&fx.repo(), &["mv", "docs/new.md", "docs/renamed.md"]);
    commit(&fx.repo(), "rename doc");
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "a rename: {}", r.text);
}

/// Section 10: a product change never skips; keyed test data runs; a tracked
/// symlink under an inert root gives no ctx; the script map (a script an
/// output phase runs reruns those two, cdo-gate, cdo-slot, awake-clock and
/// mem-floor rerun all); an ignored file in the checkout writes no record.
///
/// Planned proofs: `src` added to `pass_in`'s inert regex -> the product
/// change skips (red); `tests` added -> the fixture change skips (red); the
/// `120000` check dropped -> the symlink run skips (red); a `pass_scripts_*`
/// entry dropped -> its sub-case skips (red); `--ignored` dropped from
/// `pass_repo_clean` -> the ignored-file run records (red).
#[test]
fn what_can_change_runs() {
    let fx = Fx::new();
    fx.record();
    fx.edit("src/x.rs", "fn y() {}\n");
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "a product change: {}", r.text);
    let why = r.why("lib_cdo").unwrap_or_default();
    assert!(
        why.starts_with("differs: inputs (tree ")
            && why.ends_with(": 1 of 1 changed path(s) keyed by content)"),
        "{}",
        r.text
    );
    fx.edit("tests/fixtures/x", "b\n");
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "keyed test data: {}", r.text);
    // The script map.
    fx.edit("scripts/ir-cache-report-check", "# x\n");
    let r = fx.skip(&[]);
    assert_eq!(r.skipped(), of(&NOT_OUTPUT), "{}", r.text);
    for s in [
        "scripts/cdo-gate",
        "scripts/cdo-slot",
        "scripts/awake-clock",
        "scripts/mem-floor",
        "scripts/build-entry",
        "scripts/board",
    ] {
        fx.edit(s, "# x\n");
        let r = fx.skip(&[]);
        assert!(r.skipped().is_empty(), "{s}: {}", r.text);
    }
    // A tracked symlink under an inert root: no ctx (its content is a path).
    std::os::unix::fs::symlink("../src/x.rs", fx.repo().join("docs/link")).unwrap();
    commit(&fx.repo(), "link");
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    assert_eq!(
        r.why("lsp").as_deref(),
        Some("no ctx: a tracked symlink under an inert folder: docs/link"),
        "{}",
        r.text
    );
    crate::git::run(&fx.repo(), &["rm", "-q", "docs/link"]);
    commit(&fx.repo(), "no link");
    fx.record();
    // An ignored file in the checkout: no record (and no skip).
    write(&fx.repo().join("scratch.log"), "x\n");
    let before = fx.records();
    let r = fx.gate(&[], &[]).ok();
    assert!(
        r.text
            .contains("no pass record can be written: the checkout is not clean"),
        "{}",
        r.text
    );
    assert_eq!(fx.records(), before, "{}", r.text);
    std::fs::remove_file(fx.repo().join("scratch.log")).unwrap();
    // A skip-worktree file edited: `git status` reads clean, the bytes are not
    // HEAD's. No skip and no record (sol code review r1).
    // Proof: pass_flagged's call dropped from pass_repo_clean -> skips (red).
    crate::git::run(&fx.repo(), &["update-index", "--skip-worktree", "src/x.rs"]);
    append(&fx.repo().join("src/x.rs"), "fn z() {}\n");
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    assert!(
        r.text.contains(
            "no phase can be skipped: the checkout: a tracked file git does not compare \
             (assume-unchanged or skip-worktree): S src/x.rs"
        ),
        "{}",
        r.text
    );
    assert_eq!(fx.records(), before, "{}", r.text);
}

/// Section 10: binaries differ (the output phases run, four skip); a stale
/// executable (the listing names `cli-new`, `cli-old` is still there) runs;
/// across checkouts (a record in worktree A, worktree B on the same tree) runs.
///
/// Planned proofs: every phase keyed with every test line (one digest for
/// all) -> the four run too (red); bins lines hashed without their path -> the
/// renamed executable skips (red). Worktree B is kept apart twice (its
/// executable paths, and the ctx's cargo-config lines name its folder), so
/// no single break turns it red; the assertion pins which reason is named
/// first.
#[test]
fn binaries_are_keyed() {
    let fx = Fx::new();
    fx.record();
    fx.set_exe("cli", "stub cli v2\n");
    let r = fx.skip(&[]);
    assert_eq!(r.skipped(), of(&NOT_OUTPUT), "{}", r.text);
    for p in OUTPUT {
        assert_eq!(
            r.why(p).as_deref(),
            Some("differs: binaries (cli)"),
            "{}",
            r.text
        );
    }
    // The same bytes under a new name; the old file is still in target/.
    let r = fx.skip(&[("STUB_CLI_NAME", "cli-new")]);
    assert_eq!(r.skipped(), of(&NOT_OUTPUT), "{}", r.text);
    assert!(
        fx.repo().join("target/cdo/deps/cli-old").exists(),
        "precondition: the stale executable is there"
    );
    // Another checkout of the same tree.
    let b = fx.root.join("wt-b");
    crate::git::run(
        &fx.repo(),
        &["worktree", "add", "-q", "--detach", b.to_str().unwrap()],
    );
    let r = fx.run_in(&b, &["--skip-proven"], &[]).ok();
    assert!(r.skipped().is_empty(), "{}", r.text);
    // ⟨TLS-376⟩ Both parts that hold the checkout's path are named.
    let why = r.why("lsp").unwrap_or_default();
    assert!(
        why.starts_with("differs: binaries (") && why.contains("; context (cargo-config "),
        "{}",
        r.text
    );
}

/// Section 10: each context field runs every phase when it changes (grammar
/// commit, rustc, cc, an ancestor cargo config (also one above the physical
/// folder of a checkout reached through a symlink), `~/.al-sem/config.json`, an
/// `.app` byte, the workspace HEAD, `COLUMNS`, `GIT_CONFIG_GLOBAL`); an
/// ignored `.al` file or a tracked symlink in the workspace, and a symlink in
/// the grammar clone that leaves it, give no ctx. Python bytecode in the
/// grammar clone does not. sol code review r1: CDO_WS given through a symlink,
/// an assume-unchanged workspace file, a changed tracked file or an ignored
/// non-`.app` file in `.alpackages` give no ctx (each case names its proof).
///
/// Planned proofs: each field dropped from `pass_ctx` (or the three
/// `GIT_CONFIG_*` names from `pass_keyed_env`) -> its sub-case skips (red);
/// `--ignored` dropped from the workspace status -> the ignored `.al` run
/// skips (red); the workspace symlink find dropped -> the symlink run skips
/// (red); the grammar's leaving-symlink loop dropped -> that run skips (red).
#[test]
fn context_is_keyed() {
    let fx = Fx::new();
    fx.record();
    let none_skipped = |what: &str, r: Run| {
        assert!(r.skipped().is_empty(), "{what}: {}", r.text);
        r
    };
    write(&fx.grammar().join("grammar.js"), "v2\n");
    commit(&fx.grammar(), "v2");
    none_skipped("grammar commit", fx.skip(&[]));
    none_skipped("rustc", fx.skip(&[("STUB_RUSTC", "bbbb")]));
    none_skipped("cc", fx.skip(&[("STUB_CC", "stub cc 2.0")]));
    let ancestor = fx.root.join(".cargo/config.toml");
    write(&ancestor, "[build]\n");
    none_skipped("ancestor cargo config", fx.skip(&[]));
    std::fs::remove_file(&ancestor).unwrap();
    // A checkout reached through a symlink in another folder: cargo reads the
    // configs above its PHYSICAL folder (the fixture root), which the logical
    // walk never visits. Proof: the `cargo-config-phys` walk dropped from
    // pass_ctx -> this run skips every phase (red).
    let other = tempfile::tempdir().unwrap();
    let via = other.path().canonicalize().unwrap().join("link");
    std::os::unix::fs::symlink(fx.repo(), &via).unwrap();
    let r = fx.run_in(&via, &[], &[]).ok();
    assert!(
        r.text.contains(": 6 phase(s)"),
        "via a symlink records: {}",
        r.text
    );
    let r = fx.run_in(&via, &["--skip-proven"], &[]).ok();
    assert_eq!(r.skipped(), all(), "the control via a symlink: {}", r.text);
    write(&ancestor, "[build]\n");
    none_skipped(
        "physical-parent cargo config",
        fx.run_in(&via, &["--skip-proven"], &[]).ok(),
    );
    std::fs::remove_file(&ancestor).unwrap();
    let user = fx.root.join("home/.al-sem/config.json");
    write(&user, "{}\n");
    none_skipped("al-sem config", fx.skip(&[]));
    std::fs::remove_file(&user).unwrap();
    append(&fx.cdo().join("Cloud/.alpackages/a.app"), "x");
    none_skipped(".app byte", fx.skip(&[]));
    write(&fx.cdo().join("Cloud/y.al"), "codeunit 50101 Y {}\n");
    commit(&fx.cdo(), "y");
    none_skipped("workspace HEAD", fx.skip(&[]));
    none_skipped("COLUMNS", fx.skip(&[("COLUMNS", "99")]));
    let git_config = fx.root.join("gitconfig");
    write(&git_config, "");
    let gc = git_config.to_str().unwrap();
    none_skipped("GIT_CONFIG_GLOBAL", fx.skip(&[("GIT_CONFIG_GLOBAL", gc)]));
    // The control: back to the last recorded state, everything skips.
    let r = fx.skip(&[]);
    assert_eq!(r.skipped(), all(), "{}", r.text);
    // Python bytecode in the grammar clone is no input: still everything skips.
    // Proof: drop the `__pycache__` filter in pass_ctx -> "no ctx" (red).
    let pyc = fx.grammar().join("tools/__pycache__/a.pyc");
    write(&pyc, "x");
    let r = fx.skip(&[]);
    assert_eq!(r.skipped(), all(), "{}", r.text);
    std::fs::remove_dir_all(fx.grammar().join("tools")).unwrap();
    // No ctx: an ignored file in the workspace (outside .alpackages/).
    let ignored = fx.cdo().join("Cloud/ignored.al");
    write(&ignored, "x\n");
    let r = none_skipped("ignored .al", fx.skip(&[]));
    assert!(
        r.why("lsp")
            .unwrap_or_default()
            .starts_with("no ctx: the CDO workspace is not clean"),
        "{}",
        r.text
    );
    std::fs::remove_file(&ignored).unwrap();
    // No ctx: a (tracked) symlink in the workspace.
    std::os::unix::fs::symlink("x.al", fx.cdo().join("Cloud/link.al")).unwrap();
    commit(&fx.cdo(), "link");
    let r = none_skipped("workspace symlink", fx.skip(&[]));
    assert!(
        r.why("lsp")
            .unwrap_or_default()
            .starts_with("no ctx: a symlink in the CDO workspace"),
        "{}",
        r.text
    );
    crate::git::run(&fx.cdo(), &["rm", "-q", "Cloud/link.al"]);
    commit(&fx.cdo(), "no link");
    let no_ctx = |what: &str, r: Run, why: &str| {
        let r = none_skipped(what, r);
        assert!(
            r.why("lsp")
                .unwrap_or_default()
                .starts_with(&format!("no ctx: {why}")),
            "{what}: {}",
            r.text
        );
    };
    // (sol code review r1) Each case below once let a phase skip on inputs
    // the key did not describe.
    // CDO_WS through a symlink: the phases would see another path than the
    // key's. Proof: the canonical-path check dropped -> it skips on the
    // record just made with the real path (red).
    fx.record();
    let link = fx.root.join("ws-link");
    std::os::unix::fs::symlink(fx.cdo().join("Cloud"), &link).unwrap();
    no_ctx(
        "CDO_WS via a symlink",
        fx.run_ws(&fx.repo(), &link, &["--skip-proven"], &[]).ok(),
        "CDO_WS is not its canonical path",
    );
    // An assume-unchanged workspace file edited: `git status` reads clean.
    // Proof: pass_flagged's workspace call dropped -> it skips (red).
    crate::git::run(
        &fx.cdo(),
        &["update-index", "--assume-unchanged", "Cloud/x.al"],
    );
    append(&fx.cdo().join("Cloud/x.al"), "// edited\n");
    no_ctx(
        "assume-unchanged",
        fx.skip(&[]),
        "the CDO workspace: a tracked file git does not compare",
    );
    crate::git::run(
        &fx.cdo(),
        &["update-index", "--no-assume-unchanged", "Cloud/x.al"],
    );
    crate::git::run(&fx.cdo(), &["checkout", "-q", "--", "Cloud/x.al"]);
    // In `.alpackages`, only ignored `.app` files pass: a tracked file changed,
    // or any other ignored file, is not clean. Proof: the old filter (every
    // `.alpackages` line dropped) -> both skip (red).
    write(&fx.cdo().join("Cloud/.alpackages/meta.json"), "m\n");
    crate::git::run(&fx.cdo(), &["add", "-f", "Cloud/.alpackages/meta.json"]);
    crate::git::run(&fx.cdo(), &["commit", "-qm", "meta"]);
    fx.record();
    append(&fx.cdo().join("Cloud/.alpackages/meta.json"), "n\n");
    no_ctx(
        "tracked .alpackages file",
        fx.skip(&[]),
        "the CDO workspace is not clean",
    );
    crate::git::run(
        &fx.cdo(),
        &["checkout", "-q", "--", "Cloud/.alpackages/meta.json"],
    );
    write(&fx.cdo().join("Cloud/.alpackages/c.json"), "c\n");
    no_ctx(
        "ignored non-.app file in .alpackages",
        fx.skip(&[]),
        "the CDO workspace is not clean",
    );
    std::fs::remove_file(fx.cdo().join("Cloud/.alpackages/c.json")).unwrap();
    let r = fx.skip(&[]);
    assert_eq!(r.skipped(), all(), "the control: {}", r.text);
    // (sol code review r2) A submodule: no check looks inside it, so its files
    // could change unseen. Proof: the gitlink check dropped from pass_flagged
    // -> the reason is no longer the submodule (red).
    let sub = fx.cdo().join("Cloud/sub");
    write(&sub.join("f.al"), "codeunit 50102 S {}\n");
    crate::git::run(&sub, &["init", "-q"]);
    commit(&sub, "sub");
    commit(&fx.cdo(), "gitlink");
    no_ctx(
        "submodule",
        fx.skip(&[]),
        "the CDO workspace: a submodule, whose files no check here reads: Cloud/sub",
    );
    crate::git::run(&fx.cdo(), &["rm", "-q", "--cached", "Cloud/sub"]);
    std::fs::remove_dir_all(&sub).unwrap();
    commit(&fx.cdo(), "no gitlink");
    // No ctx: a symlink in the grammar clone that points outside it.
    std::os::unix::fs::symlink("/etc/hostname", fx.grammar().join("out")).unwrap();
    commit(&fx.grammar(), "out");
    let r = none_skipped("grammar symlink", fx.skip(&[]));
    assert!(
        r.why("lsp")
            .unwrap_or_default()
            .starts_with("no ctx: a symlink in the grammar clone points outside it"),
        "{}",
        r.text
    );
}

/// Section 10: a refused environment name (an engine switch, an engine test
/// seam, a build override) means nothing skipped and nothing recorded.
///
/// Planned proof: the `ALSEM_` alternative dropped from `pass_refused_re` ->
/// the `ALSEM_IR_CACHE` run skips (red).
#[test]
fn env_refusal_skips_and_records_nothing() {
    let fx = Fx::new();
    fx.record();
    let before = fx.records();
    for (k, v) in [
        ("ALSEM_IR_CACHE", "on"),
        ("L4_CANONICAL_DUMP", "x"),
        ("RUSTFLAGS", "x"),
        // ⟨TLS-384⟩ Test-runner controls. Proof: the `RUST_TEST_` alternative
        // dropped from `pass_refused_re` -> the shuffle run skips (red).
        ("RUST_TEST_SHUFFLE", "1"),
        ("NEXTEST_PROFILE", "x"),
    ] {
        let r = fx.skip(&[(k, v)]);
        assert!(r.skipped().is_empty(), "{k}: {}", r.text);
        assert!(
            r.text.contains(&format!(
                "no phase can be skipped: the environment sets {k}"
            )),
            "{k}: {}",
            r.text
        );
        assert_eq!(fx.records(), before, "{k}: a record was written");
    }
    // ⟨TLS-384⟩ The kraken container sets NEXTEST_TEST_THREADS for every session and
    // no phase runs nextest: it must cost no skip (else no landing here skips).
    // Proof: `NEXTEST_TEST_THREADS` dropped from `pass_harmless_re` -> no skip (red).
    let r = fx.skip(&[("NEXTEST_TEST_THREADS", "4")]);
    assert_eq!(r.skipped(), all(), "{}", r.text);
}

/// ⟨TLS-384⟩ The byte key holds a tracked symlink's text, never what it points at,
/// so ANY tracked symlink means nothing skipped and nothing recorded: even the most
/// innocent shape, a link to a tracked source beside it. (Judging targets was beaten
/// twice in review; the repo tracks none.) `fx.record()` first is the control: the
/// same checkout without the link records.
///
/// Proof (/work/.al-sem/tools-notes/tls384/proofs.md): `pass_links_why`'s call in
/// `pass_prepare` dropped -> the run with the link records (red).
#[test]
fn tracked_symlink_skips_and_records_nothing() {
    let fx = Fx::new();
    fx.record();
    std::os::unix::fs::symlink("x.rs", fx.repo().join("src/ok.rs")).unwrap();
    commit(&fx.repo(), "link");
    let before = fx.records();
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    assert!(
        r.text.contains(
            "no phase can be skipped: a tracked symlink (its target is not keyed): src/ok.rs"
        ),
        "{}",
        r.text
    );
    assert_eq!(fx.records(), before, "a record was written: {}", r.text);
}

/// ⟨TLS-384 r2, sol⟩ `pass_in` failing with a reason nobody can read still refuses.
/// A tracked symlink under an inert folder makes `pass_in` fail (its reason goes to
/// `pass/in.<phase>`); a stub `cat` that cannot read `pass/in.*` loses the reason.
/// Before the fallback, `pass_prepare` returned with no reason set and the run
/// recorded (and skipped the later symlink check).
///
/// Proof (/work/.al-sem/tools-notes/tls384/proofs.md): the
/// `pass_off=${pass_off:-"cannot key the tree for $p"}` fallback dropped -> the run
/// records (red).
#[test]
fn unreadable_tree_key_failure_records_nothing() {
    let fx = Fx::new();
    fx.record();
    std::os::unix::fs::symlink("../src/x.rs", fx.repo().join(".kraken/link")).unwrap();
    commit(&fx.repo(), "link");
    let bin = fx.root.join("stub/bin");
    exe(
        &bin.join("cat"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *\"/pass/in.\"*) exit 1 ;; esac\nexec '{}' \"$@\"\n",
            real("cat", &bin).display()
        ),
    );
    let before = fx.records();
    let r = fx.gate(&[], &[]);
    assert!(
        r.text
            .contains("no pass record can be written: cannot key the tree for "),
        "{}",
        r.text
    );
    assert_eq!(fx.records(), before, "a record was written: {}", r.text);
}

/// ⟨TLS-397⟩ A stub `tool` that exits `rc` when its arguments match the shell
/// pattern `when`, and otherwise hands over to the real one.
fn stub_fails(fx: &Fx, tool: &str, when: &str, rc: u8) {
    let bin = fx.root.join("stub/bin");
    exe(
        &bin.join(tool),
        &format!(
            "#!/bin/sh\ncase \"$*\" in {when}) exit {rc} ;; esac\nexec '{}' \"$@\"\n",
            real(tool, &bin).display()
        ),
    );
}

/// ⟨TLS-397⟩ A recorded tree, then `--skip-proven` under a fault: it must skip
/// nothing, say `why`, and write no record.
fn refuses_under_fault(fx: &Fx, env: &[(&str, &str)], why: &str) {
    let before = fx.records();
    let r = fx.skip(env);
    assert!(r.skipped().is_empty(), "{}", r.text);
    assert!(
        r.text.contains(&format!("no phase can be skipped: {why}")),
        "{}",
        r.text
    );
    assert_eq!(fx.records(), before, "a record was written: {}", r.text);
}

/// ⟨TLS-397⟩ A failed `git ls-tree` in `pass_in` refuses. The `git ls-tree | awk`
/// pipe sees git's status only through cdo-gate's `set -o pipefail`; this pins it.
///
/// Proof (/work/.al-sem/tools-notes/tls397/proofs.md): `local -; set +o pipefail`
/// in `pass_in` -> the run records under the empty tree's key (red).
#[test]
fn failed_tree_listing_records_nothing() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "git", "*\" ls-tree -r --full-tree HEAD\"", 1);
    refuses_under_fault(&fx, &[], "git ls-tree failed");
}

/// ⟨TLS-397⟩ A failed list of the keyed scripts in `pass_in` refuses. On master
/// it left `keep` empty: the scripts were keyed by name only, and the run
/// recorded. The stub `paste` fails only on that list (it holds
/// `scripts/target_heal.py`, the last of `pass_scripts_all`).
///
/// Proof: master's unchecked `keep=" $(...) "` back -> the run records (red).
#[test]
fn failed_keyed_script_list_records_nothing() {
    let fx = Fx::new();
    fx.record();
    let bin = fx.root.join("stub/bin");
    exe(
        &bin.join("paste"),
        &format!(
            "#!/bin/sh\nf=$(mktemp) || exit 1\ncat >\"$f\"\n\
             if grep -qx scripts/target_heal.py \"$f\"; then rm -f \"$f\"; exit 1; fi\n\
             '{}' \"$@\" <\"$f\"; rc=$?; rm -f \"$f\"; exit $rc\n",
            real("paste", &bin).display()
        ),
    );
    refuses_under_fault(&fx, &[], "the keyed script list failed");
}

/// ⟨TLS-397⟩ The tracked-symlink listing (TLS-384) failing refuses. The report-only
/// inputs key lists the same way first (`pass_ikey_links`), so the stub `git`
/// fails only the second `ls-files -s -z`: the guard's own.
///
/// Proof: its `|| { echo ...; return; }` dropped -> the run skips (red).
#[test]
fn failed_symlink_listing_records_nothing() {
    let fx = Fx::new();
    fx.record();
    let bin = fx.root.join("stub/bin");
    exe(
        &bin.join("git"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *\" ls-files -s -z\")\n\
             n=$(($(cat \"$STUB_FX/lsfiles.n\" 2>/dev/null || echo 0) + 1))\n\
             echo $n >\"$STUB_FX/lsfiles.n\"; [ $n -ne 2 ] || exit 1 ;; esac\n\
             exec '{}' \"$@\"\n",
            real("git", &bin).display()
        ),
    );
    refuses_under_fault(&fx, &[], "cannot list the tracked symlinks");
    let n = std::fs::read_to_string(fx.root.join("lsfiles.n")).unwrap();
    assert_eq!(
        n.trim(),
        "2",
        "precondition: two listings, the guard's second"
    );
}

/// ⟨TLS-397⟩ The tracked-symlink count (TLS-384) failing refuses. The stub prints
/// a well-formed `0` and exits 2, so only the status half of the check sees it.
///
/// Proof: `$? -le 1 &&` dropped from the check -> the count reads as 0 and the
/// run skips (red).
#[test]
fn failed_symlink_count_records_nothing() {
    let fx = Fx::new();
    fx.record();
    let bin = fx.root.join("stub/bin");
    exe(
        &bin.join("grep"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in \"-zc ^120000 \"*) echo 0; exit 2 ;; esac\nexec '{}' \"$@\"\n",
            real("grep", &bin).display()
        ),
    );
    refuses_under_fault(&fx, &[], "cannot count the tracked symlinks");
}

/// ⟨TLS-397⟩ The start-up environment scan (TLS-384) failing refuses. The stub
/// `paste` fails only on the scan's input (it holds the planted refused name).
///
/// Proof: the scan's `|| pass_env_refused=...` dropped -> the refused name is
/// lost and the run skips (red).
#[test]
fn failed_env_scan_refuses() {
    let fx = Fx::new();
    fx.record();
    let bin = fx.root.join("stub/bin");
    exe(
        &bin.join("paste"),
        &format!(
            "#!/bin/sh\nf=$(mktemp) || exit 1\ncat >\"$f\"\n\
             if grep -q RUST_TEST_SHUFFLE \"$f\"; then rm -f \"$f\"; exit 1; fi\n\
             '{}' \"$@\" <\"$f\"; rc=$?; rm -f \"$f\"; exit $rc\n",
            real("paste", &bin).display()
        ),
    );
    refuses_under_fault(
        &fx,
        &[("RUST_TEST_SHUFFLE", "1")],
        "the environment sets (the environment could not be read)",
    );
}

/// ⟨TLS-397⟩ An inherited `nocasematch` (bash turns on what `BASHOPTS` names)
/// cannot make the env rule's exact names match another case:
/// `CARGO_BUILD_jobs` is refused, not the harmless `CARGO_BUILD_JOBS`.
///
/// Proof: `shopt -u nocasematch` dropped -> the name passes as harmless and the
/// run skips (red).
#[test]
fn nocasematch_keeps_the_env_rule_exact() {
    let on = crate::clean_env::command("bash")
        .args(["-c", "shopt -q nocasematch"])
        .env("BASHOPTS", "nocasematch")
        .status()
        .unwrap();
    assert!(on.success(), "precondition: bash applies BASHOPTS");
    let fx = Fx::new();
    fx.record();
    refuses_under_fault(
        &fx,
        &[("BASHOPTS", "nocasematch"), ("CARGO_BUILD_jobs", "1")],
        "the environment sets CARGO_BUILD_jobs",
    );
}

/// ⟨TLS-398⟩ A recorded tree, then `--skip-proven` under a fault that leaves the run
/// keyed but a phase without a key: nothing skips, each phase says `no ctx: why`,
/// and no record is written.
fn no_key_under_fault(fx: &Fx, env: &[(&str, &str)], why: &str) {
    let before = fx.records();
    let r = fx.skip(env);
    assert!(r.skipped().is_empty(), "{}", r.text);
    assert!(r.text.contains(&format!("no ctx: {why}")), "{}", r.text);
    assert_eq!(fx.records(), before, "a record was written: {}", r.text);
}

/// ⟨TLS-398⟩ 1a. The submodule check's grep failing refuses (its 1 is "none", 2
/// is no answer). Proof: red on master's script (`|| true` read 2 as "none").
#[test]
fn failed_submodule_check_refuses() {
    let fx = Fx::new();
    fx.record();
    // `pass_grep` hands grep its text as a file, the last argument.
    stub_fails(&fx, "grep", "\"-m 1 ^160000 \"*", 2);
    refuses_under_fault(&fx, &[], "the checkout: cannot check for submodules");
}

/// ⟨TLS-398⟩ 1b. The assume-unchanged check's grep failing refuses. On master an
/// assume-unchanged file, edited, read as clean, and the phases skipped on HEAD's
/// tree. Proof: red on master's script (it skips).
#[test]
fn failed_assume_unchanged_check_refuses() {
    let fx = Fx::new();
    fx.record();
    crate::git::run(
        &fx.repo(),
        &["update-index", "--assume-unchanged", "src/x.rs"],
    );
    append(&fx.repo().join("src/x.rs"), "fn y() {}\n");
    stub_fails(&fx, "grep", "\"-m 1 -v ^H \"*", 2);
    refuses_under_fault(
        &fx,
        &[],
        "the checkout: cannot check for files git does not compare",
    );
}

/// ⟨TLS-398⟩ 1c. The grammar clone's status filter failing refuses. On master a
/// modified grammar file read as clean, and the key holds only the clone's HEAD.
/// Proof: red on master's script (it skips).
#[test]
fn failed_grammar_status_filter_refuses() {
    let fx = Fx::new();
    fx.record();
    append(&fx.grammar().join("grammar.js"), "v2\n");
    stub_fails(&fx, "grep", "*__pycache__/*", 2);
    refuses_under_fault(&fx, &[], "cannot filter the grammar clone's status");
}

/// ⟨TLS-398⟩ 1d. The CDO workspace's status filter failing refuses. On master a
/// modified tracked `.al` read as clean, and the key holds only the workspace's
/// HEAD. Proof: red on master's script (it skips).
#[test]
fn failed_workspace_status_filter_refuses() {
    let fx = Fx::new();
    fx.record();
    append(&fx.cdo().join("Cloud/x.al"), "// edited\n");
    stub_fails(&fx, "grep", "*alpackages*", 2);
    refuses_under_fault(&fx, &[], "cannot filter the CDO workspace's status");
}

/// ⟨TLS-398⟩ 2. A failed write of the context file refuses. A stub `mkdir` makes
/// `<run>/pass/ctx` a folder as the run's `pass/` is made (the run folder's name
/// cannot be planted first), so the write fails. Not reproduced on master: its
/// record writer reads the context again and gave up ("could not write the pass
/// record"). Proof: the new `|| { pass_fail=…; }` dropped -> red.
#[test]
fn failed_context_write_records_nothing() {
    let fx = Fx::new();
    fx.record();
    plant_dir_in_pass(&fx, "ctx");
    refuses_under_fault(&fx, &[], "cannot write the context file");
}

/// A stub `mkdir` that makes `<run>/pass/<name>` a folder as the run's `pass/` is
/// made (the run folder's name cannot be planted first), so a write to that file
/// fails.
fn plant_dir_in_pass(fx: &Fx, name: &str) {
    let bin = fx.root.join("stub/bin");
    let mkdir = real("mkdir", &bin);
    exe(
        &bin.join("mkdir"),
        &format!(
            "#!/bin/sh\n'{m}' \"$@\" || exit\n\
             if [ \"$1\" = -p ] && [ $# -eq 2 ]; then\n\
             case \"$2\" in */cdo-gate-logs/*/pass) '{m}' -p \"$2/{name}\" ;; esac; fi\n",
            m = mkdir.display()
        ),
    );
}

/// ⟨TLS-398⟩ 3. A failed read of the workspace's HEAD refuses. On master the key
/// then held no workspace commit. Proof: red on master's script (it recorded).
#[test]
fn failed_workspace_head_records_nothing() {
    let fx = Fx::new();
    fx.record();
    let when = format!("\"-C {} rev-parse HEAD\"", fx.cdo().display());
    stub_fails(&fx, "git", &when, 1);
    refuses_under_fault(&fx, &[], "no commit in the CDO workspace");
}

/// ⟨TLS-398⟩ 4a. A failed read of a phase's tree key gives that phase no key.
/// Proof: red on master's script (`in=` empty, and the run recorded).
#[test]
fn failed_tree_key_read_records_nothing() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "cat", "*/pass/in.*", 1);
    no_key_under_fault(&fx, &[], "cannot read the tree key");
}

/// ⟨TLS-398⟩ 4b. A failed read of the context file gives each phase no key. Not
/// reproduced on master, for the same reason as 2. Proof: the new check dropped
/// -> red.
#[test]
fn failed_context_read_records_nothing() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "cat", "*/pass/ctx", 1);
    no_key_under_fault(&fx, &[], "cannot hash the context");
}

/// ⟨TLS-398⟩ 5. A failed read of a phase's command gives that phase no key.
/// Proof: red on master's script (an empty command, and the run recorded).
#[test]
fn failed_phase_command_records_nothing() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "cat", "*/pass/*.cmd", 1);
    no_key_under_fault(&fx, &[], "cannot record the phase command");
}

/// ⟨TLS-398⟩ 6. A failed list of the `LC_*`/`CLICOLOR*` names refuses. On master
/// the key then held none of them, so a run with a new `LC_` value matched the
/// record. Proof: red on master's script (it skips).
#[test]
fn failed_locale_name_list_refuses() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "grep", "\"-E ^(LC_|CLICOLOR) \"*", 2);
    refuses_under_fault(
        &fx,
        &[("LC_TLS398", "x")],
        "cannot list the LC_* and CLICOLOR* names",
    );
}

/// ⟨TLS-398⟩ 7 (sol r1 P1-1). A temp file `pass_grep` cannot make is no answer,
/// never "none": a here-string bash could not make gave status 1, grep's "none",
/// so a full $TMPDIR read every clean check as clean. The edited assume-unchanged
/// file is what the first such check would have let through. Proof: pass_grep's
/// `return 2` on a failed mktemp made `return 1` -> red (the phases skip).
#[test]
fn failed_temp_file_refuses() {
    let fx = Fx::new();
    fx.record();
    crate::git::run(
        &fx.repo(),
        &["update-index", "--assume-unchanged", "src/x.rs"],
    );
    append(&fx.repo().join("src/x.rs"), "fn y() {}\n");
    stub_fails(&fx, "mktemp", "*", 1);
    refuses_under_fault(&fx, &[], "the checkout: cannot check for submodules");
}

/// ⟨TLS-398⟩ 8 (sol r1 P1-2). A config file the key cannot hash refuses: it was
/// keyed as "unreadable", a value two faulted runs shared whatever the file held.
/// Proof: red on master's script (it skips).
#[test]
fn unreadable_config_refuses() {
    let fx = Fx::new();
    let config = fx.root.join("home/.al-sem/config.json");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    write(&config, "{}\n");
    fx.record();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&config).is_ok() {
        return; // root reads any file: no fault to inject
    }
    let why = format!("cannot hash {}", config.display());
    refuses_under_fault(&fx, &[], &why);
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// ⟨TLS-398⟩ 9 (sol r1 P1-4). A failed symlink scan of the grammar clone refuses:
/// its status was lost in `done < <(find ...)`, so a link out of the clone went
/// unseen. Proof: red on master's script (it skips).
#[test]
fn failed_grammar_symlink_scan_refuses() {
    let fx = Fx::new();
    fx.record();
    let g = fx.grammar().display().to_string();
    stub_fails(
        &fx,
        "find",
        &format!("\"-P {g} -path {g}/.git -prune -o -type l \"*"),
        1,
    );
    refuses_under_fault(&fx, &[], "cannot scan the grammar clone for symlinks");
}

/// ⟨TLS-398⟩ 11 (Opus r1 P2-1). A file system type `stat` cannot read refuses:
/// two failed reads were two equal empty strings, and the check passed. Proof:
/// red on master's script (it skips).
#[test]
fn failed_file_system_type_refuses() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "stat", "\"-f -c %T \"*", 1);
    refuses_under_fault(&fx, &[], "cannot read the file system type of");
}

/// ⟨TLS-398⟩ 10 (sol r1 P1-4). A failed symlink scan of the CDO workspace refuses:
/// its status was ignored, so a link to a package outside went unseen. Proof: red
/// on master's script (it skips).
#[test]
fn failed_workspace_symlink_scan_refuses() {
    let fx = Fx::new();
    fx.record();
    let w = fx.cdo().display().to_string();
    stub_fails(
        &fx,
        "find",
        &format!("\"-P {w} -path {w}/.git -prune -o -type l \"*"),
        1,
    );
    refuses_under_fault(&fx, &[], "cannot scan the CDO workspace for symlinks");
}

/// ⟨TLS-290⟩ ALSEM_REMOTE_GATE (ci-steps' test-step switch; no phase runs ci-steps)
/// is harmless: a run with it set records, and a `--skip-proven` with it set skips.
/// Its test hook ALSEM_REMOTE_GATE_TIMEOUT_S stays refused.
#[test]
fn remote_gate_switch_keeps_records_and_skips() {
    let fx = Fx::new();
    let on = [("ALSEM_REMOTE_GATE", "1")];
    let r = fx.gate(&[], &on).ok();
    assert!(r.text.contains(": 6 phase(s)"), "it records: {}", r.text);
    let r = fx.skip(&on);
    assert_eq!(r.skipped(), all(), "{}", r.text);
    let out = crate::clean_env::command("bash")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/cdo-gate"))
        .args([
            "--env-class",
            "ALSEM_REMOTE_GATE",
            "ALSEM_REMOTE_GATE_TIMEOUT_S",
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "ALSEM_REMOTE_GATE other\nALSEM_REMOTE_GATE_TIMEOUT_S refused\n"
    );
}

/// Section 10, the record's conditions: the record-time recheck (a phase
/// changes the grammar commit, or the listing); the ctime walk's both halves
/// (an edit restored with `cp -p`: no record; untouched: recorded); the probe
/// tick; a find error; the file system types; a failing, a VOID and a cut
/// record; the record age; a pre-submit record alone never skips.
///
/// Planned proofs: `pass_recheck` returning at once -> the grammar and
/// listing runs record (red); the walk dropped, or its `-print` -> the `cp -p`
/// run records (red); the probe loop dropped -> no probe newer than the stamp
/// (red); find's status ignored -> the unreadable-folder run records (red);
/// the `stat -f` check dropped -> the xfs run records (red); `pass_record`
/// before the rc check -> the failing run records (red); `pass_read`
/// accepting a file without `end` -> the cut record skips (red); the 30-day
/// check dropped -> the old record skips (red).
#[test]
fn record_conditions() {
    fn no_record(fx: &Fx, what: &str, env: &[(&str, &str)], code: i32) -> Run {
        let before = fx.records();
        let r = fx.gate(&[], env);
        assert_eq!(r.code, Some(code), "{what}: {}", r.text);
        assert_eq!(
            fx.records(),
            before,
            "{what}: a record was written: {}",
            r.text
        );
        r
    }
    // A phase commits to the grammar clone (a fixture of its own: the new
    // commit stays and would change every later key here).
    let fg = Fx::new();
    fg.record();
    let grammar_commit = format!(
        "echo v9 > '{0}/grammar.js'; git -C '{0}' -c user.name=t -c user.email=t@t commit -qam v9",
        fg.grammar().display()
    );
    let r = no_record(
        &fg,
        "grammar commit",
        &[("STUB_ON", "--test lsp"), ("STUB_DO", &grammar_commit)],
        0,
    );
    assert!(r.text.contains("cdo-gate: no pass record: "), "{}", r.text);
    drop(fg);
    let fx = Fx::new();
    fx.record();
    let unchanged = |what: &str, env: &[(&str, &str)], code: i32| no_record(&fx, what, env, code);
    // A phase changes an executable (restored after).
    let lsp = fx.root.join("stub/exe/lsp");
    let new_exe = format!("echo 'stub lsp v9' > '{}'", lsp.display());
    unchanged(
        "listing",
        &[("STUB_ON", "--test lsp"), ("STUB_DO", &new_exe)],
        0,
    );
    fx.set_exe("lsp", "stub lsp v1\n");
    // (Fable code review r1 P2-1) A phase changes a context field outside
    // both walked roots: only the record-time re-compare of the ctx sees it.
    // Proof: the ctx compare dropped from pass_recheck -> a record (red).
    let user = fx.root.join("home/.al-sem/config.json");
    let write_user = format!(
        "mkdir -p '{0}' && echo '{{}}' > '{1}'",
        user.parent().unwrap().display(),
        user.display()
    );
    let r = unchanged(
        "user config",
        &[("STUB_ON", "--test lsp"), ("STUB_DO", &write_user)],
        0,
    );
    assert!(
        r.text
            .contains("cdo-gate: no pass record: the context changed: al-sem-config "),
        "{}",
        r.text
    );
    std::fs::remove_file(&user).unwrap();
    // (Fable code review r1 P2-2) A phase leaves an ignored file in the
    // checkout: only pass_recheck's clean check sees it (TLS-87's looks at
    // tracked files). Proof: that check dropped from pass_recheck -> a
    // record (red).
    let scratch = fx.repo().join("left.log");
    let leave = format!("echo x > '{}'", scratch.display());
    let r = unchanged(
        "file left in the checkout",
        &[("STUB_ON", "--test lsp"), ("STUB_DO", &leave)],
        0,
    );
    assert!(
        r.text
            .contains("cdo-gate: no pass record: the checkout is not clean"),
        "{}",
        r.text
    );
    std::fs::remove_file(&scratch).unwrap();
    // The ctime walk: a workspace file edited and restored with its mtime.
    let x = fx.cdo().join("Cloud/x.al");
    let restore = format!(
        "cp -p '{0}' '{0}.bak'; echo y >> '{0}'; cp -p '{0}.bak' '{0}'; rm '{0}.bak'",
        x.display()
    );
    let r = unchanged(
        "cp -p",
        &[("STUB_ON", "--test lsp"), ("STUB_DO", &restore)],
        0,
    );
    assert!(r.text.contains("ctime walk: "), "{}", r.text);
    // Untouched: recorded (the other half).
    let before = fx.records();
    let r = fx.gate(&[], &[]).ok();
    assert_ne!(fx.records(), before, "an untouched run records: {}", r.text);
    // The tick: the probe's ctime is later than the stamp's before any phase.
    let probe = r.logs().join("pass/probe");
    let stamp = r.logs().join("pass/stamp");
    let newer = std::process::Command::new("find")
        .arg(&probe)
        .arg("-cnewer")
        .arg(&stamp)
        .output()
        .unwrap();
    assert!(
        !newer.stdout.is_empty(),
        "the probe is not newer than the stamp"
    );
    // The file system types differ (a stub `stat -f`): no record.
    unchanged("file systems", &[("STUB_FS", "xfs")], 0);
    // The walk's find failing: no record. (⟨TLS-398⟩ A folder sealed before the
    // run is now refused earlier, by the symlink scan of the same roots, so the
    // walk's own find is failed by a stub.)
    stub_fails(&fx, "find", "*\"-prune -o -cnewer \"*", 1);
    let r = unchanged("find error", &[], 0);
    std::fs::remove_file(fx.root.join("stub/bin/find")).unwrap();
    assert!(r.text.contains("ctime walk: find failed"), "{}", r.text);
    // A failing run and a VOID run: no record.
    unchanged("failing", &[("STUB_FAIL", "--test lsp")], 1);
    let sleep_log = fx.root.join("sleep.jsonl");
    let sl = sleep_log.to_str().unwrap();
    unchanged(
        "VOID",
        &[
            ("STUB_FAIL", "--test lsp"),
            ("STUB_SLEEP_LINE", "1"),
            ("CDO_SLEEP_LOG", sl),
        ],
        66,
    );
    // A cut record never counts: lib_cdo runs, the rest skip.
    let rec = fx.record_of("lib_cdo");
    let text = std::fs::read_to_string(&rec).unwrap();
    std::fs::write(&rec, text.trim_end().strip_suffix("end").unwrap()).unwrap();
    let r = fx.skip(&[]);
    assert_eq!(
        r.skipped(),
        of(&[
            "program_resolve_harness",
            "lsp",
            "l4_summary_differential",
            "output_cdo",
            "output_cdo_impact"
        ]),
        "{}",
        r.text
    );
    // A record whose real run is 31 days old: runs.
    let rec = fx.record_of("lsp");
    let text = std::fs::read_to_string(&rec).unwrap();
    let old = std::process::Command::new("date")
        .args(["-u", "-d", "31 days ago", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    let old = String::from_utf8_lossy(&old.stdout).trim().to_string();
    let first = text.lines().next().unwrap();
    let rest = first.split_once(' ').unwrap().1;
    std::fs::write(&rec, text.replacen(first, &format!("time={old} {rest}"), 1)).unwrap();
    let r = fx.skip(&[]);
    assert!(!r.skipped().contains(&"lsp".to_string()), "{}", r.text);
    // The TLS-87 pre-submit record alone never skips.
    assert!(
        std::fs::read_dir(fx.root.join("presubmit"))
            .unwrap()
            .count()
            > 0,
        "precondition: a pre-submit record"
    );
    std::fs::remove_dir_all(fx.pass()).unwrap();
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    assert_eq!(r.why("lsp").as_deref(), Some("no record"), "{}", r.text);
}

/// ⟨TLS-318⟩ T7: the pre-submit record's change check is not TLS-232's. A
/// mixed run (lib_cdo runs, its executable changed; five phases skip) whose
/// running phase creates and deletes an untracked file in a tracked folder:
/// the change check refuses the pre-submit record, yet the run passes, the
/// five stay skipped, nothing reads `inputs moved`, and lib_cdo's pass record
/// is still written. Proofs: proofs.md "R1 separate", "R1 legacy state".
#[test]
fn presubmit_change_check_leaves_pass_records_alone() {
    let fx = Fx::new();
    let r = fx.gate(&[], &[]).ok();
    assert!(r.text.contains(": 6 phase(s)"), "{}", r.text);
    assert!(
        r.text.contains("pre-submit record for tree"),
        "precondition: a clean run here writes the pre-submit record: {}",
        r.text
    );
    fx.set_exe("lib", "stub lib v2\n");
    let f = fx.repo().join("src/scratch.rs");
    let act = format!("echo x > '{0}'; rm '{0}'", f.display());
    let r = fx.skip(&[("STUB_ON", "--exact"), ("STUB_DO", &act)]);
    assert_eq!(r.skipped().len(), 5, "{}", r.text);
    assert!(!r.skipped().contains(&"lib_cdo".to_string()), "{}", r.text);
    assert!(!r.text.contains("inputs moved"), "{}", r.text);
    assert!(!r.logs().join("inputs-moved").exists(), "{}", r.text);
    assert!(
        r.text
            .contains("no pre-submit record: src changed during the run (ctime)"),
        "{}",
        r.text
    );
    let lib: Vec<_> = std::fs::read_dir(fx.pass().join("bins/lib_cdo"))
        .unwrap()
        .collect();
    assert_eq!(lib.len(), 2, "lib_cdo's new key got its record: {}", r.text);
}

/// Section 10: after phases were skipped, a later phase (only lib_cdo runs:
/// its executable changed) edits a tracked file, commits to the grammar, or
/// changes the listing: the run FAILS with `inputs moved`, and `--summary=`
/// replays the FAIL.
///
/// Planned proofs: the recheck dropped (no `inputs-moved`) -> the runs pass
/// (red); `summarize` not reading `inputs-moved` -> the runs and the replay
/// pass (red).
#[test]
fn end_revalidation_fails_a_moved_run() {
    // A fixture per case: each change stays.
    for what in [
        "a tracked file",
        "the grammar commit",
        "the listing",
        "the context",
        "a file left in the checkout",
    ] {
        let fx = Fx::new();
        fx.record();
        fx.set_exe("lib", "stub lib v2\n");
        let act = match what {
            "a tracked file" => format!("echo z >> '{}'", fx.repo().join("src/x.rs").display()),
            "the grammar commit" => format!(
                "echo v8 > '{0}/grammar.js'; git -C '{0}' -c user.name=t -c user.email=t@t commit -qam v8",
                fx.grammar().display()
            ),
            "the listing" => format!(
                "echo '# v3' >> '{}'",
                fx.root.join("stub/exe/alsem").display()
            ),
            // Fable code review r1 P2-1: outside both walked roots.
            "the context" => format!(
                "mkdir -p '{0}' && echo '{{}}' > '{0}/config.json'",
                fx.root.join("home/.al-sem").display()
            ),
            // P2-2: an ignored file, which TLS-87's tracked-file check misses.
            _ => format!("echo x > '{}'", fx.repo().join("left.log").display()),
        };
        let r = fx.gate(
            &["--skip-proven"],
            &[("STUB_ON", "--exact"), ("STUB_DO", &act)],
        );
        assert_eq!(r.code, Some(1), "{what}: {}", r.text);
        assert_eq!(
            r.skipped().len(),
            5,
            "{what}: precondition, five skipped: {}",
            r.text
        );
        let line = "cdo-gate:   inputs moved during the run after phases were skipped as proven: ";
        assert!(r.text.contains(line), "{what}: {}", r.text);
        let replay = crate::clean_env::command("bash")
            .arg(fx.repo().join("scripts/cdo-gate"))
            .arg(format!("--summary={}", r.logs().display()))
            .output()
            .unwrap();
        let replayed = String::from_utf8_lossy(&replay.stdout);
        assert_eq!(replay.status.code(), Some(1), "{what}: {replayed}");
        assert!(replayed.contains(line), "{what}: {replayed}");
    }
}

const MOVED: &str = "cdo-gate:   inputs moved during the run after phases were skipped as proven: ";

/// ⟨TLS-401⟩ A recorded tree, then `--skip-proven` where `lib` runs (a new
/// executable) and changes a tracked file while the other five skip.
fn moved_skip_run(fx: &Fx) -> Run {
    fx.set_exe("lib", "stub lib v2\n");
    let act = format!("echo z >> '{}'", fx.repo().join("src/x.rs").display());
    fx.gate(
        &["--skip-proven"],
        &[("STUB_ON", "--exact"), ("STUB_DO", &act)],
    )
}

/// `--summary=<logs>` of a past run.
fn replay(fx: &Fx, logs: &Path) -> Run {
    let out = crate::clean_env::command("bash")
        .arg(fx.repo().join("scripts/cdo-gate"))
        .arg(format!("--summary={}", logs.display()))
        .output()
        .unwrap();
    Run {
        code: out.status.code(),
        text: String::from_utf8_lossy(&out.stdout).into_owned(),
    }
}

/// ⟨TLS-524⟩ The summary says `SLOW` for a phase over its fixed limit in scripts/phase-limits,
/// and still passes. At the limit it says nothing. Not judged: a phase skipped as proven, one
/// that failed, and one the host slept through. The speed check's own waits come off its
/// seconds first. A phase or a machine without a limit is named.
///
/// Planned proofs, each alone in scripts/cdo-gate: `<=` -> `<` (`lsp` is slow); the `.skipped`
/// check dropped (`lib_cdo` is slow); the `suspended` check dropped (`output_cdo` is slow); the
/// exit code not read (`speed_build` is slow); `waited` left at 0, or the gate's wait left out
/// of it (`speed` says other seconds); the line for a missing limit dropped.
#[test]
fn summary_warns_of_a_phase_over_its_fixed_limit() {
    let fx = Fx::new();
    let table = "# a comment line of words\n\
                 host:other build 1\n\
                 host:test build 100\nhost:test speed 500\nhost:test lsp 20\n\
                 host:test program_resolve_harness 60\nhost:test lib_cdo 1\n\
                 host:test output_cdo 1\nhost:test speed_build 1\n";
    write(&fx.repo().join("scripts/phase-limits"), table);
    let logs = fx.root.join("times");
    for (phase, secs) in [
        ("build", 101),
        ("speed", 900),
        ("program_resolve_harness", 5),
        ("lsp", 20),
        ("l4_summary_differential", 7),
        ("lib_cdo", 50),
        ("output_cdo", 50),
    ] {
        write(
            &logs.join(format!("{phase}.status")),
            &format!("0 {secs}\n"),
        );
        let ran = "    1 test result: ok. 3 passed; 0 failed\n";
        write(&logs.join(format!("{phase}.log")), ran);
    }
    write(&logs.join("lib_cdo.skipped"), "identical binaries\n");
    write(
        &logs.join("phases.times"),
        "10 start output_cdo\n60 suspended output_cdo 40\n60 end output_cdo\n",
    );
    write(&logs.join("speed_build.status"), "1 50\n");
    // cdo-speed's lines around the waits for a running build and for the machine's gate (30 s by
    // their stamps), and the three that end another wait: 70 + 200 + 95 s.
    let speed_log = |last: u32| {
        format!(
            "  \x20 10 cdo-speed: timed host: {{}}\n\
             \x20  35 cdo-speed: instructions: counted per call\n\
             \x20  40 cdo-speed: the laptop's gate is held still\n\
             \x20 110 cdo-speed: warm-up: host CPU pressure 3.0 % (avg60, host), calm enough after 70 s\n\
             \x20 300 cdo-speed: r1: host CPU pressure 40.0 % (avg60) stayed above 15.0 % for 200 s: running anyway, UNDER LOAD\n\
             \x20 400 cdo-speed: r2: acpitz 90.0 C at the start, 79.0 C after {last} s\n\
             \x20 900 cdo-speed: PASS\n"
        )
    };
    write(&logs.join("speed.log"), &speed_log(200));
    let speed = std::fs::read_to_string(fx.repo().join("scripts/cdo-speed")).unwrap();
    for said in [
        "calm enough after ",
        ") stayed above {",
        " C after {",
        "}timed host: {json.dumps(host)}",
        "\"the laptop's gate is held still\"",
    ] {
        assert!(speed.contains(said), "cdo-speed no longer logs {said:?}");
    }

    let summary = |machine: &str| {
        let out = crate::clean_env::command("bash")
            .env("KRAKEN_TARGET", machine)
            .arg(fx.repo().join("scripts/cdo-gate"))
            .arg(format!("--summary={}", logs.display()))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(out.status.code(), Some(0), "a warning only: {text}");
        let mut said: Vec<String> = text
            .lines()
            .filter(|l| l.contains("SLOW") || l.contains("not judged"))
            .map(str::to_owned)
            .collect();
        said.sort();
        said
    };
    let build = "cdo-gate:   SLOW build: 101 s, limit 100 s";
    let no_limit = "cdo-gate:   phase times not judged, no limit in scripts/phase-limits: \
                    l4_summary_differential";
    assert_eq!(summary("host:test"), [build, no_limit]);
    write(&logs.join("speed.log"), &speed_log(95));
    let slow = "cdo-gate:   SLOW speed: 505 s, limit 500 s (without its 395 s of waiting for \
                a free machine)";
    assert_eq!(summary("host:test"), [build, slow, no_limit]);
    let none = "cdo-gate:   phase times not judged: scripts/phase-limits has no line for this \
                machine (host:new)";
    assert_eq!(summary("host:new"), [none]);
}

/// ⟨TLS-524⟩ The table itself: every line is `<machine> <phase> <seconds>`, no phase twice.
/// The fixed limits of a machine cover every phase of the gate.
#[test]
fn phase_limits_name_every_phase_once() {
    let table = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/phase-limits");
    let table = std::fs::read_to_string(table).unwrap();
    let mut seen: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for line in table.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split(' ').collect();
        assert!(f.len() == 3 && f[2].parse::<u32>().is_ok(), "{line}");
        seen.entry(f[0]).or_default().push(f[1]);
    }
    assert!(!seen.is_empty());
    for (machine, mut phases) in seen {
        phases.sort_unstable();
        let mut want = vec!["build", "land-gh-ci", "output_cdo", "output_cdo_impact"];
        want.extend(["speed", "speed_build"]);
        want.extend(NOT_OUTPUT);
        want.sort_unstable();
        assert_eq!(phases, want, "{machine}");
    }
}

/// ⟨TLS-401⟩ 1. A moved run that skipped FAILs although its copy of the end
/// recheck failed: master FAILed only on the copy (`inputs-moved`), so a failed
/// `cp` read as PASS. Proof: red on master's script (exit 0, a false pass).
#[test]
fn failed_moved_copy_still_fails() {
    let fx = Fx::new();
    fx.record();
    stub_fails(&fx, "cp", "*inputs-moved*", 1);
    let r = moved_skip_run(&fx);
    assert_eq!(
        r.skipped().len(),
        5,
        "precondition, five skipped: {}",
        r.text
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
}

/// ⟨TLS-401⟩ 2. A moved run that skipped FAILs although the end recheck could
/// not be stored, and says its replay cannot show why. On master the store's
/// failure lost the answer (and the copy of a folder failed): PASS. Proof: red on
/// master's script; the in-memory verdict dropped -> red.
#[test]
fn failed_recheck_store_still_fails() {
    let fx = Fx::new();
    fx.record();
    plant_dir_in_pass(&fx, "recheck");
    let r = moved_skip_run(&fx);
    assert_eq!(
        r.skipped().len(),
        5,
        "precondition, five skipped: {}",
        r.text
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
    assert!(
        r.text.contains("cannot store the end revalidation"),
        "{}",
        r.text
    );
    assert_eq!(end_of(&fx, &r)["inputs_moved"], true, "{}", r.text);
    // (sol r1) The replay cannot read the stored answer: a FAIL, never a PASS.
    let again = replay(&fx, &r.logs());
    assert_eq!(again.code, Some(1), "{}", again.text);
    assert!(again.text.contains("cannot be read"), "{}", again.text);
    // (Opus r1 P2) The run kept its "not judged" marker, which says why.
    assert!(
        again.text.contains("was not stored: not judged"),
        "{}",
        again.text
    );
}

/// ⟨TLS-404⟩ The mkdir stub plants `pass/<name>` as an EMPTY regular file the gate
/// cannot write (mode 0444; the tests do not run as root, and a root run fails the
/// callers' "the store failed" precondition loudly). A write to it fails and leaves
/// it empty and readable. The run folder it planted in goes to [`run_dir_file`].
fn plant_ro_file_in_pass(fx: &Fx, name: &str) {
    let bin = fx.root.join("stub/bin");
    let mkdir = real("mkdir", &bin);
    exe(
        &bin.join("mkdir"),
        &format!(
            "#!/bin/sh\n'{m}' \"$@\" || exit\n\
             if [ \"$1\" = -p ] && [ $# -eq 2 ]; then\n\
             case \"$2\" in */cdo-gate-logs/*/pass) [ -e \"$2/{name}\" ] || \
             {{ : >\"$2/{name}\" && chmod 444 \"$2/{name}\" && \
             printf '%s\\n' \"${{2%/pass}}\" >'{d}'; }} ;; esac; fi\n",
            m = mkdir.display(),
            d = run_dir_file(fx).display()
        ),
    );
}

/// Where `plant_ro_file_in_pass` writes the run folder it planted in.
fn run_dir_file(fx: &Fx) -> PathBuf {
    fx.root.join("stub/run-dir")
}

/// The moved skip run of `moved_skip_run`, whose end revalidation store fails and
/// leaves an EMPTY `pass/recheck`, which a replay reads as "nothing moved".
fn moved_skip_run_empty_recheck(fx: &Fx, extra_act: &str) -> Run {
    plant_ro_file_in_pass(fx, "recheck");
    fx.set_exe("lib", "stub lib v2\n");
    let act = format!(
        "echo z >> '{}'; {extra_act}",
        fx.repo().join("src/x.rs").display()
    );
    let r = fx.gate(
        &["--skip-proven"],
        &[("STUB_ON", "--exact"), ("STUB_DO", &act)],
    );
    assert_eq!(
        r.skipped().len(),
        5,
        "precondition, five skipped: {}",
        r.text
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
    assert!(
        r.text.contains("cannot store the end revalidation"),
        "precondition, the store failed (not root?): {}",
        r.text
    );
    let recheck = r.logs().join("pass/recheck");
    assert!(
        recheck.is_file() && std::fs::metadata(&recheck).unwrap().len() == 0,
        "precondition, an empty regular pass/recheck: {}",
        r.text
    );
    r
}

/// ⟨TLS-404⟩ 2a. The twin of `failed_recheck_store_still_fails` whose failed store
/// leaves an EMPTY regular file: the replay reads it as "nothing moved", so only the
/// kept marker stops a PASS. Proof: `keep_marker=1` dropped -> red (replay PASS).
#[test]
fn empty_recheck_store_still_fails_its_replay() {
    let fx = Fx::new();
    fx.record();
    let r = moved_skip_run_empty_recheck(&fx, ":");
    let again = replay(&fx, &r.logs());
    assert_eq!(again.code, Some(1), "{}", again.text);
    assert!(
        again.text.contains("was not stored: not judged"),
        "{}",
        again.text
    );
}

/// ⟨TLS-404⟩ 1. On a system that does not count memory kills (`uname -s` stubbed
/// to Darwin), a moved run that skipped, whose end revalidation store fails AND
/// whose late marker write (`keep_marker`) fails too, still replays as a FAIL: the
/// "not judged" marker written at the start stays. The last phase makes the late
/// write fail either way, in the exact run folder the mkdir stub recorded: the
/// marker read-only when it is there, else a dangling symlink in its place (no
/// file, as on master; the replay tests `-e`, which a dangling link fails). The
/// replay must show the START marker's own text: had the late write succeeded, it
/// would say "was not stored" instead. On master's script the replay PASSed (no
/// marker was ever written off Linux). Proof: the new start write dropped -> red.
#[test]
fn non_linux_replay_keeps_not_judged() {
    let fx = Fx::new();
    let bin = fx.root.join("stub/bin");
    let real_uname = real("uname", &bin);
    exe(
        &bin.join("uname"),
        &format!(
            "#!/bin/sh\n[ \"$*\" = -s ] && {{ echo Darwin; exit 0; }}\nexec '{u}' \"$@\"\n",
            u = real_uname.display()
        ),
    );
    // (Opus r1) A clean non-Linux run still removes the start marker and replays as a PASS.
    let rec = fx.gate(&[], &[]).ok();
    assert!(rec.text.contains(": 6 phase(s)"), "{}", rec.text);
    assert!(
        !rec.logs().join("memory-kill").exists(),
        "a clean end removes the marker: {}",
        rec.text
    );
    assert_eq!(replay(&fx, &rec.logs()).code, Some(0), "{}", rec.text);
    let fault = format!(
        "d=$(cat '{}'); if [ -e \"$d/memory-kill\" ]; then chmod 444 \"$d/memory-kill\"; \
         else ln -s /nonexistent/memory-kill \"$d/memory-kill\"; fi",
        run_dir_file(&fx).display()
    );
    let r = moved_skip_run_empty_recheck(&fx, &fault);
    assert!(
        r.text
            .contains("memory kills not checked: this system doesn't count them"),
        "precondition, the non-Linux path: {}",
        r.text
    );
    assert_eq!(
        std::fs::read_to_string(run_dir_file(&fx))
            .unwrap()
            .trim_end(),
        r.logs().to_str().unwrap(),
        "precondition, the fault hit this run's folder: {}",
        r.text
    );
    // ⟨TLS-407⟩ The start marker itself, byte for byte (the replay prints the same
    // text for an empty or unreadable marker, so its line alone proves less).
    assert_eq!(
        std::fs::read_to_string(r.logs().join("memory-kill")).unwrap_or_default(),
        "cdo-gate: FAIL: this run did not reach its end, or has no final count of memory \
         kills: not judged. Re-run it.\n",
        "the start marker, unchanged: {}",
        r.text
    );
    let again = replay(&fx, &r.logs());
    assert_eq!(again.code, Some(1), "{}", again.text);
    assert!(
        again
            .text
            .contains("this run did not reach its end, or has no final count"),
        "the start marker's text (the late write failed): {}",
        again.text
    );
}

/// ⟨TLS-406⟩ A run with a speed phase whose `speed.status` is never written (here a
/// directory stands where it goes, so run_phase's write fails) FAILs live with speed
/// "missing", and its `--summary=` replay FAILs the same way: the run recorded at its
/// start that it has a speed phase (`speed.required`). On master's script the replay
/// left speed out of its phases (it went by speed.status alone) and said PASS.
/// x86-64 (`on_host`) needs no timed-hosts entry; the stub cdo-speed builds nothing.
/// Proof: the replay's `speed.required` read dropped -> red.
#[test]
fn lost_speed_status_still_fails_its_replay() {
    let fx = Fx::new();
    let r = speed_lane_run(&fx);
    let missing = |text: &str| {
        text.lines()
            .any(|l| l.starts_with("cdo-gate:   speed ") && l.contains("FAILED (missing)"))
    };
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(missing(&r.text), "the live run: {}", r.text);
    assert!(
        r.logs().join("speed.status").is_dir(),
        "precondition, the status write failed: {}",
        r.text
    );
    let again = replay(&fx, &r.logs());
    assert_eq!(again.code, Some(1), "{}", again.text);
    assert!(missing(&again.text), "the replay: {}", again.text);
}

/// ⟨TLS-406⟩ A gate run with a speed phase, on x86-64 (`on_host`: no timed-hosts
/// entry needed), on a lane branch with a product edit (so TLS-20 keeps the phase).
/// The stub cdo-speed logs each call to `speed-calls` and builds nothing; its timing
/// call plants a directory where `speed.status` goes, so run_phase's write fails.
fn speed_lane_run(fx: &Fx) -> Run {
    let repo = fx.repo();
    exe(
        &repo.join("scripts/cdo-speed"),
        "#!/bin/bash\n\
         echo \"$*\" >>\"$STUB_FX/speed-calls\"\n\
         case \" $* \" in *' --build-only '*) exit 0 ;; esac\n\
         while [ $# -gt 0 ] && [ \"$1\" != --out ]; do shift; done\n\
         [ $# -ge 2 ] || { echo \"stub cdo-speed: no --out\" >&2; exit 9; }\n\
         mkdir -p \"$2\" \"$(dirname \"$2\")/speed.status\"\n\
         echo \"cdo-speed: PASS\"\n",
    );
    commit(&repo, "stub cdo-speed");
    crate::git::run(&repo, &["checkout", "-qb", "lane"]);
    fx.edit("src/x.rs", "// product\n");
    fx.run_on(Some("x86_64"), &repo, &fx.cdo().join("Cloud"), &[], &[])
}

/// ⟨TLS-406⟩ (sol r1) A run that cannot record its speed phase refuses before
/// either build (a directory planted at `speed.required` when the run makes its
/// `pass` folder), and its replay FAILs as "not judged": the refusal comes after
/// oom_start, so the marker stays. Proofs: the refusal dropped -> red (the run
/// builds); the write moved after the builds -> red (a build was called).
#[test]
fn unwritable_speed_required_refuses_before_any_build() {
    let fx = Fx::new();
    let bin = fx.root.join("stub/bin");
    let mkdir = real("mkdir", &bin);
    exe(
        &bin.join("mkdir"),
        &format!(
            "#!/bin/sh\n'{m}' \"$@\" || exit\n\
             if [ \"$1\" = -p ] && [ $# -eq 2 ]; then\n\
             case \"$2\" in */cdo-gate-logs/*/pass) '{m}' -p \"${{2%/pass}}/speed.required\" ;; esac; fi\n",
            m = mkdir.display()
        ),
    );
    fx.reset_calls();
    let r = speed_lane_run(&fx);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("cannot write") && r.text.contains("speed.required; nothing was built"),
        "{}",
        r.text
    );
    assert!(
        !fx.calls().contains("--no-run"),
        "no test build: {}",
        r.text
    );
    let speed_calls = std::fs::read_to_string(fx.root.join("speed-calls")).unwrap_or_default();
    assert!(
        !speed_calls.contains("--build-only"),
        "no speed build: {speed_calls}\n{}",
        r.text
    );
    let again = replay(&fx, &r.logs());
    assert_eq!(again.code, Some(1), "{}", again.text);
    assert!(again.text.contains("not judged"), "{}", again.text);
}

/// ⟨TLS-401⟩ 2b (Opus r1 P1). A recheck whose cargo listing cannot be written at
/// the end is no "nothing moved": `pass_listing` set no reason, so the recheck
/// printed an empty line, which `$(…)` read as nothing. A run that skipped then
/// FAILs. Proof: the listing write's check and the recheck's default reason both
/// dropped -> red (a PASS).
#[test]
fn failed_end_listing_write_fails_a_skip() {
    let fx = Fx::new();
    fx.record();
    plant_dir_in_pass(&fx, "bins.end");
    let r = fx.gate(&["--skip-proven"], &[]);
    assert_eq!(
        r.skipped().len(),
        6,
        "precondition, all skipped: {}",
        r.text
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
    assert!(
        r.text.contains("cannot write the cargo listing"),
        "{}",
        r.text
    );
}

/// ⟨TLS-401⟩ 3. A run with no skip whose inputs moved and whose end recheck
/// could not be stored writes no record. The moved input is the per-user config
/// (in the context, outside the checkout): a tracked file is caught again by the
/// record's own HEAD-tree check. On master the stored answer was lost, so the run
/// recorded. Proof: red on master's script; pass_record's in-memory check
/// dropped -> red.
#[test]
fn failed_recheck_store_records_nothing() {
    let fx = Fx::new();
    plant_dir_in_pass(&fx, "recheck");
    let act = format!(
        "mkdir -p '{0}' && echo '{{}}' > '{0}/config.json'",
        fx.root.join("home/.al-sem").display()
    );
    let r = fx.gate(&[], &[("STUB_ON", "--exact"), ("STUB_DO", &act)]);
    assert!(fx.records().is_empty(), "recorded: {}", r.text);
    assert!(
        r.text
            .contains("cdo-gate: no pass record: the context changed"),
        "{}",
        r.text
    );
    assert_eq!(end_of(&fx, &r)["inputs_moved"], true, "{}", r.text);
    // Nothing skipped: the run's verdict does not depend on the lost answer, so
    // it drops its marker, and the replay gives the live verdict.
    let again = replay(&fx, &r.logs());
    assert_eq!(again.code, r.code, "{}\n---\n{}", r.text, again.text);
}

/// ⟨TLS-401⟩ 4. A phase whose key cannot be written runs ("no ctx"), the others
/// still skip. On master it skipped on the key held in memory: no wrong skip
/// (the key was right), a missing refusal. Proof: red on master's script (the
/// message); the write check dropped -> red.
#[test]
fn failed_key_write_runs_the_phase() {
    let fx = Fx::new();
    fx.record();
    plant_dir_in_pass(&fx, "lsp.key");
    let r = fx.skip(&[]);
    assert_eq!(r.skipped().len(), 5, "{}", r.text);
    assert!(!r.skipped().contains(&"lsp".to_string()), "{}", r.text);
    assert_eq!(
        r.why("lsp").as_deref(),
        Some("no ctx: cannot make or write the phase key"),
        "{}",
        r.text
    );
}

/// ⟨TLS-401⟩ 4b (sol r1). A phase key that is no whole sha256 gives every phase
/// no ctx: a stub `sha256sum` prints a short digest for the key's own input (the
/// parts text, which starts `in=`; the report-only inputs key's text starts so
/// too, and gets the same short digest, which only that report sees). Every
/// other hash stays real. Proof: the 64-hex check dropped -> red (the phases run
/// on a plain miss instead).
#[test]
fn malformed_key_runs_every_phase() {
    let fx = Fx::new();
    fx.record();
    let bin = fx.root.join("stub/bin");
    let real_sum = real("sha256sum", &bin);
    exe(
        &bin.join("sha256sum"),
        &format!(
            "#!/bin/sh\n[ $# -eq 0 ] || exec '{s}' \"$@\"\n\
             t=$(mktemp) || exit 1\ncat >\"$t\"\n\
             if [ \"$(head -c 3 \"$t\")\" = in= ]; then echo 'abc  -'; rc=0;\n\
             else '{s}' <\"$t\"; rc=$?; fi\nrm -f \"$t\"\nexit $rc\n",
            s = real_sum.display()
        ),
    );
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    for p in PHASES {
        assert_eq!(
            r.why(p).as_deref(),
            Some("no ctx: cannot make or write the phase key"),
            "{p}: {}",
            r.text
        );
    }
}

/// ⟨TLS-404⟩ 2b. A phase key whose hash prints a whole, correct digest but exits
/// nonzero gives every phase no ctx too: a failed hash is no key. The stub
/// `sha256sum` hashes the key's input (it starts `in=`) for real and exits 1; every
/// other hash is real. Proof: the status check (`! key=$(pass_sha …) ||`) dropped
/// -> red (the phases skip on the digest).
#[test]
fn failed_key_hash_runs_every_phase() {
    let fx = Fx::new();
    fx.record();
    let bin = fx.root.join("stub/bin");
    let real_sum = real("sha256sum", &bin);
    exe(
        &bin.join("sha256sum"),
        &format!(
            "#!/bin/sh\n[ $# -eq 0 ] || exec '{s}' \"$@\"\n\
             t=$(mktemp) || exit 1\ncat >\"$t\"\n\
             '{s}' <\"$t\"; rc=$?\n\
             if [ \"$(head -c 3 \"$t\")\" = in= ]; then rc=1; fi\nrm -f \"$t\"\nexit $rc\n",
            s = real_sum.display()
        ),
    );
    let r = fx.skip(&[]);
    assert!(r.skipped().is_empty(), "{}", r.text);
    for p in PHASES {
        assert_eq!(
            r.why(p).as_deref(),
            Some("no ctx: cannot make or write the phase key"),
            "{p}: {}",
            r.text
        );
    }
}

/// The `.skipped` entries of every run folder of `fx`, as a shell glob.
fn skip_files_glob(fx: &Fx) -> String {
    format!("'{}'/target/cdo-gate-logs/*/*.skipped", fx.repo().display())
}

/// ⟨TLS-401⟩ 6. A sequential moved run whose `.skipped` files are gone (a write
/// that left no entry) still FAILs: the live verdict knows its skips from memory
/// (`pass_skipped`). lib_cdo runs last; it moves a tracked file and removes the
/// five earlier skips' files. The run FAILs anyway (a phase with no skip file is
/// "no test ran"); this pins its reason. Proof: `((pass_skipped)) ||` dropped
/// from the verdict -> red (the "inputs moved" line is missing).
#[test]
fn lost_skip_files_still_fail_a_moved_run() {
    let fx = Fx::new();
    fx.record();
    fx.set_exe("lib", "stub lib v2\n");
    let act = format!(
        "echo z >> '{}'; rm -f {}",
        fx.repo().join("src/x.rs").display(),
        skip_files_glob(&fx)
    );
    let r = fx.gate(
        &["--skip-proven"],
        &[("STUB_ON", "--exact"), ("STUB_DO", &act)],
    );
    let skips = r.text.lines().filter(|l| l.contains("] skipped:")).count();
    assert_eq!(skips, 5, "precondition, five skipped: {}", r.text);
    assert!(!r.text.contains("layout: parallel"), "{}", r.text);
    let left = std::fs::read_dir(r.logs())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".skipped")
        })
        .count();
    assert_eq!(left, 0, "precondition, no skip file left: {}", r.text);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
}

/// ⟨TLS-401⟩ 7. In the parallel layout lane 2 runs in a background subshell, so
/// its skips reach the verdict only as `.skipped` entries; an EMPTY one (a write
/// that failed part way) still counts. The output phases run (a new `cli`) in the
/// main shell, lane 2 skips three phases, and lib_cdo, last in lane 2, moves a
/// tracked file and empties those three files. The run FAILs anyway (an empty
/// skip file is "no test ran"); this pins its reason. Proof: the file side
/// narrowed to non-empty files -> red (the "inputs moved" line is missing).
#[test]
fn empty_lane2_skip_files_still_fail_a_moved_run() {
    let fx = Fx::new();
    fx.record();
    fx.set_exe("lib", "stub lib v2\n");
    fx.set_exe("cli", "stub cli v2\n");
    let mem = fx.root.join("mem");
    write(&mem.join("meminfo"), "MemAvailable: 30720000 kB\n");
    write(&mem.join("memory.max"), "max\n");
    write(&mem.join("memory.events"), "oom_kill 0\n");
    let act = format!(
        "echo z >> '{}'; for f in {}; do : > \"$f\"; done",
        fx.repo().join("src/x.rs").display(),
        skip_files_glob(&fx)
    );
    let r = fx.gate(
        &["--skip-proven"],
        &[
            ("STUB_ON", "--exact"),
            ("STUB_DO", &act),
            ("CDO_GATE_LAYOUT", "parallel"),
            ("CDO_GATE_MEMINFO", mem.join("meminfo").to_str().unwrap()),
            ("CDO_GATE_CGROUP", mem.to_str().unwrap()),
            ("CDO_GATE_LANE2_CPUS", "0"),
        ],
    );
    assert!(
        r.text.contains("layout: parallel: "),
        "precondition: {}",
        r.text
    );
    let skips: Vec<&str> = r
        .text
        .lines()
        .filter(|l| l.contains("] skipped:"))
        .collect();
    assert_eq!(
        skips.len(),
        3,
        "precondition, lane 2 skipped three: {}",
        r.text
    );
    assert!(
        skips.iter().all(|l| !l.contains("[output_cdo")),
        "precondition, the main shell skipped nothing: {}",
        r.text
    );
    for p in ["program_resolve_harness", "lsp", "l4_summary_differential"] {
        let f = r.logs().join(format!("{p}.skipped"));
        assert_eq!(
            std::fs::metadata(&f).map(|m| m.len()).ok(),
            Some(0),
            "{p}: {}",
            r.text
        );
    }
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
}

/// ⟨TLS-401⟩ 5. An old run folder (its moved answer in `inputs-moved`, no
/// `pass/recheck`) still replays as a FAIL. Proof: the replay's `inputs-moved`
/// read dropped -> red.
#[test]
fn old_run_folder_replays_its_moved_verdict() {
    let fx = Fx::new();
    fx.record();
    let r = moved_skip_run(&fx);
    assert_eq!(r.code, Some(1), "{}", r.text);
    let logs = r.logs();
    std::fs::remove_file(logs.join("pass/recheck")).unwrap();
    let _ = std::fs::remove_file(logs.join("inputs-moved"));
    write(
        &logs.join("inputs-moved"),
        "tracked files were modified: src/x.rs\n",
    );
    let old = replay(&fx, &logs);
    assert_eq!(old.code, Some(1), "{}", old.text);
    assert!(old.text.contains(MOVED), "{}", old.text);
}

/// ⟨TLS-401⟩ 9 (sol r2 P1-a). A moved run's stored answer that is a readable
/// file but whose read fails (an EIO; here a stub `head` that fails on that path
/// only) replays as a FAIL, not as "nothing moved". Proof: the read's status
/// check dropped -> red (a PASS).
#[test]
fn failed_replay_read_still_fails() {
    let fx = Fx::new();
    fx.record();
    let r = moved_skip_run(&fx);
    assert_eq!(r.code, Some(1), "{}", r.text);
    let dir = fx.root.join("replay-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let real_head = real("head", &dir);
    exe(
        &dir.join("head"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'/pass/recheck') exit 1 ;; esac\nexec '{}' \"$@\"\n",
            real_head.display()
        ),
    );
    let path = format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = crate::clean_env::command("bash")
        .arg(fx.repo().join("scripts/cdo-gate"))
        .arg(format!("--summary={}", r.logs().display()))
        .env("PATH", path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("cannot be read"), "{text}");
}

/// A stub `git` that, on the `nth` checkout clean check (counted from now in
/// the returned file), kills the subshell running `pass_repo_clean` before it
/// prints: its `$(…)` then ends with no output and a nonzero status.
fn kill_clean_check(fx: &Fx, nth: u32) -> PathBuf {
    let bin = fx.root.join("stub/bin");
    let real_git = real("git", &bin);
    let count = fx.root.join("clean-checks");
    exe(
        &bin.join("git"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'status --porcelain --ignored --untracked-files=all -- :/'*)\n\
             echo x >> '{c}'\n\
             if [ \"$(wc -l < '{c}')\" -eq {nth} ]; then kill -9 $PPID; exit 1; fi ;;\nesac\n\
             exec '{g}' \"$@\"\n",
            c = count.display(),
            g = real_git.display()
        ),
    );
    count
}

/// ⟨TLS-401⟩ 11. The START's clean check killed before it prints is no clean
/// tree either: the run skips nothing and records nothing. Before, it read as
/// clean, so a checkout with a stray file could skip in this run alone. Proof:
/// the status check on pass_prepare's `why=$(pass_repo_clean)` dropped -> red.
#[test]
fn killed_start_clean_check_skips_nothing() {
    let fx = Fx::new();
    fx.record();
    kill_clean_check(&fx, 1);
    refuses_under_fault(&fx, &[], "the clean check did not finish");
}

/// ⟨TLS-401⟩ 10 (sol r2 P1-c). The end's clean check killed before it prints
/// (here a stub `git` kills its caller's subshell on the second clean check) is
/// no clean tree: a run that skipped FAILs. Before, the empty answer read as
/// clean and, nothing else having moved, the run PASSed. Proof: the status
/// check on `why=$(pass_repo_clean)` dropped -> red (a PASS).
#[test]
fn killed_end_clean_check_fails_a_skip() {
    let fx = Fx::new();
    fx.record();
    let count = kill_clean_check(&fx, 2);
    let r = fx.gate(&["--skip-proven"], &[]);
    assert_eq!(
        r.skipped().len(),
        6,
        "precondition, all skipped: {}",
        r.text
    );
    assert_eq!(
        std::fs::read_to_string(&count).unwrap().lines().count(),
        2,
        "precondition, two clean checks: {}",
        r.text
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(MOVED), "{}", r.text);
    assert!(
        r.text.contains("the clean check at the end did not finish"),
        "{}",
        r.text
    );
}

/// ⟨TLS-401⟩ 8 (sol r1 P1-b). A moved run's folder, archived under a path with
/// `[x]` in it, still replays as a FAIL: the skip entries are found by name, not
/// by a glob that reads `[x]` as a pattern. Proof: pass_skipped_file put back to
/// `compgen -G "$logs/*.skipped"` -> red (a PASS).
#[test]
fn moved_run_replays_from_a_bracketed_folder() {
    let fx = Fx::new();
    fx.record();
    let r = moved_skip_run(&fx);
    assert_eq!(r.code, Some(1), "{}", r.text);
    let archive = fx.root.join("a[x]b");
    std::fs::create_dir_all(&archive).unwrap();
    let copy = archive.join("run");
    let cp = std::process::Command::new("cp")
        .arg("-a")
        .arg(r.logs())
        .arg(&copy)
        .status()
        .unwrap();
    assert!(cp.success());
    let again = replay(&fx, &copy);
    assert_eq!(again.code, Some(1), "{}", again.text);
    assert!(again.text.contains(MOVED), "{}", again.text);
}

/// ⟨TLS-402⟩ A stub mkdir that, as each run folder's `pass` is made, makes each
/// `pass/<name>` a symlink to `target`: every write to it "succeeds", and what
/// reads back is the target's.
fn plant_link_in_pass(fx: &Fx, names: &[&str], target: &str) {
    let bin = fx.root.join("stub/bin");
    let mkdir = real("mkdir", &bin);
    let links: String = names
        .iter()
        // Once: the report's later `mkdir -p` of the same folder must still succeed.
        .map(|n| format!(" [ -L \"$2/{n}\" ] || ln -s '{target}' \"$2/{n}\";"))
        .collect();
    exe(
        &bin.join("mkdir"),
        &format!(
            "#!/bin/sh\n'{m}' \"$@\" || exit\n\
             if [ \"$1\" = -p ] && [ $# -eq 2 ]; then\n\
             case \"$2\" in */cdo-gate-logs/*/pass){links} ;; esac; fi\n",
            m = mkdir.display()
        ),
    );
}

/// ⟨TLS-402⟩ 1. A context file whose writes are lost (here `ctx` and the end's
/// `ctx.end` are symlinks to /dev/null in every run: every write succeeds, each
/// reads empty) records nothing. On master both copies read empty, the end
/// recheck saw them as equal, and the run recorded under a key with no context:
/// a later run with the same fault and a changed context input would skip.
/// Proof: red on master's script; the read-back dropped -> red.
#[test]
fn lost_context_write_records_nothing() {
    let fx = Fx::new();
    plant_link_in_pass(&fx, &["ctx", "ctx.end"], "/dev/null");
    let r = fx.gate(&[], &[]);
    assert!(fx.records().is_empty(), "recorded: {}", r.text);
    assert!(
        r.text
            .contains("the context file does not read back as written"),
        "{}",
        r.text
    );
}

/// ⟨TLS-402⟩ 2. A grammar symlink list that reads short (here a symlink to
/// /dev/null) is refused, so a committed symlink that points outside the clone
/// is not missed. On master the empty list read as "no symlink" and the run
/// recorded. Proof: red on master's script; the end-marker check dropped -> red.
#[test]
fn lost_grammar_link_list_records_nothing() {
    let fx = Fx::new();
    let g = fx.grammar();
    std::os::unix::fs::symlink(fx.root.join("cdo"), g.join("out")).unwrap();
    commit(&g, "an outside link");
    plant_link_in_pass(&fx, &["grammar-links"], "/dev/null");
    let r = fx.gate(&[], &[]);
    assert!(fx.records().is_empty(), "recorded: {}", r.text);
    assert!(
        r.text
            .contains("cannot read the grammar clone's symlink list"),
        "{}",
        r.text
    );
}

/// ⟨TLS-402⟩ 2b (sol r1). A lost write of pass_grep's temp file (a stub
/// `mktemp` gives a link to /dev/null for the log folder's temp files) is no
/// "no match": the checks it serves refuse, and nothing records. Without the
/// read-back the empty file read as "nothing flagged". Proof: pass_grep's `cmp`
/// dropped -> red (it records).
#[test]
fn lost_grep_temp_write_records_nothing() {
    let fx = Fx::new();
    let bin = fx.root.join("stub/bin");
    let real_mktemp = real("mktemp", &bin);
    exe(
        &bin.join("mktemp"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in */cdo-gate-logs/*/grep.XXXXXX)\n\
             t=$('{m}' \"$@\") || exit; rm -f \"$t\"; ln -s /dev/null \"$t\" && echo \"$t\"; exit ;;\n\
             esac\nexec '{m}' \"$@\"\n",
            m = real_mktemp.display()
        ),
    );
    let r = fx.gate(&[], &[]);
    assert!(fx.records().is_empty(), "recorded: {}", r.text);
    assert!(
        r.text
            .contains("no pass record can be written: the checkout: cannot check for submodules"),
        "{}",
        r.text
    );
}

/// ⟨TLS-402⟩ 2c (sol r2). pass_grep's temp file changed AFTER it was written
/// whole, just before grep reads it (a stub `grep` empties a log-folder temp
/// file, then runs): the compare after the read sees it, so it is no "no match".
/// A compare before grep passed, and the empty file read as "nothing flagged".
/// Proof: the cmp moved before the grep -> red (it records).
#[test]
fn changed_grep_temp_records_nothing() {
    let fx = Fx::new();
    let bin = fx.root.join("stub/bin");
    let real_grep = real("grep", &bin);
    exe(
        &bin.join("grep"),
        &format!(
            "#!/bin/sh\nfor last; do :; done\n\
             case \"$last\" in */cdo-gate-logs/*/grep.*) : > \"$last\" ;; esac\n\
             exec '{g}' \"$@\"\n",
            g = real_grep.display()
        ),
    );
    let r = fx.gate(&[], &[]);
    assert!(fx.records().is_empty(), "recorded: {}", r.text);
    assert!(
        r.text
            .contains("no pass record can be written: the checkout: cannot check for submodules"),
        "{}",
        r.text
    );
}

/// A `TMPDIR` inside the fixture's CDO workspace (an empty folder: git status
/// does not show it).
fn tmpdir_in_workspace(fx: &Fx) -> String {
    let t = fx.cdo().join("Cloud/tmp");
    std::fs::create_dir_all(&t).unwrap();
    t.display().to_string()
}

/// ⟨TLS-405⟩ A `TMPDIR` inside a folder the ctime walk visits (the CDO workspace's
/// git top or the grammar clone, also through a symlink) records nothing, and the
/// run says why up front; the run itself passes. This reverses TLS-402's
/// `tmpdir_in_workspace_still_records`: that held only with stub phases. A real run
/// writes there through bash (a here-string over ~64 KiB, such as the checkout's
/// `git ls-tree` listing), cargo, rustc and the tests, so the walk would refuse at
/// the end anyway. Controls: a TMPDIR outside both, one beside the workspace's top
/// sharing its name as a prefix (`cdo-tmp`), and one in the grammar clone's `.git`
/// (which the walk prunes; sol r1) still record; `.github` beside it does not
/// (Opus r1), nor a relative TMPDIR. Red on master's script (it recorded).
/// Proofs: the check dropped from pass_prepare -> red; the prefix match without
/// its slash -> red (cdo-tmp); the `.git` exception dropped -> red; the `.git`
/// exception without its slash -> red (.github); the relative check dropped -> red.
#[test]
fn tmpdir_in_a_walked_folder_records_nothing() {
    let fx = Fx::new();
    let ws = tmpdir_in_workspace(&fx);
    let grammar = fx.grammar().join("tmp");
    std::fs::create_dir_all(&grammar).unwrap();
    let link = fx.root.join("tmp-link");
    std::os::unix::fs::symlink(&ws, &link).unwrap();
    // (Opus r1) `.github` shares `.git`'s name as a prefix but is walked.
    let github = fx.grammar().join(".github/tmp");
    std::fs::create_dir_all(&github).unwrap();
    let inside = [
        (ws, "the CDO workspace"),
        (grammar.display().to_string(), "the grammar clone"),
        (link.display().to_string(), "the CDO workspace"),
        (github.display().to_string(), "the grammar clone"),
    ];
    for (t, name) in inside {
        let r = fx.gate(&[], &[("TMPDIR", &t)]).ok();
        assert!(fx.records().is_empty(), "{t}: recorded: {}", r.text);
        let why = format!("no pass record can be written: TMPDIR ({t}) is inside {name}");
        assert!(r.text.contains(&why), "{t}: {}", r.text);
    }
    // (Opus r1) A relative TMPDIR names another folder in each process: no record.
    let r = fx.gate(&[], &[("TMPDIR", "tmp")]).ok();
    assert!(fx.records().is_empty(), "relative: recorded: {}", r.text);
    assert!(
        r.text
            .contains("no pass record can be written: TMPDIR (tmp) is relative"),
        "{}",
        r.text
    );
    for t in [
        fx.root.join("tmp-out"),
        fx.root.join("cdo-tmp"),
        fx.grammar().join(".git/tmp"),
    ] {
        std::fs::create_dir_all(&t).unwrap();
        let t = t.display().to_string();
        // TMPDIR is keyed (pass_keyed_env), so each control adds 6 records of its own.
        let before = fx.records().len();
        let r = fx.gate(&[], &[("TMPDIR", &t)]).ok();
        assert!(r.text.contains(": 6 phase(s)"), "{t}: {}", r.text);
        assert_eq!(fx.records().len(), before + 6, "{t}: {}", r.text);
    }
}

/// ⟨TLS-405⟩ (sol r1) Nor does such a TMPDIR skip: a symlinked TMPDIR records the
/// phases while it points outside; then, with the same keyed value, it points into
/// the workspace, and a `--skip-proven` run skips nothing and says why. On master's
/// script that run skipped (the key holds TMPDIR's value, not where it points).
/// Proof: the check dropped from pass_prepare -> red (it skips).
#[test]
fn tmpdir_in_a_walked_folder_skips_nothing() {
    let fx = Fx::new();
    let out = fx.root.join("tmp-out");
    std::fs::create_dir_all(&out).unwrap();
    let link = fx.root.join("tmp-link");
    std::os::unix::fs::symlink(&out, &link).unwrap();
    let t = link.display().to_string();
    let r = fx.gate(&[], &[("TMPDIR", &t)]).ok();
    assert!(
        r.text.contains(": 6 phase(s)"),
        "precondition, recorded: {}",
        r.text
    );
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(tmpdir_in_workspace(&fx), &link).unwrap();
    let r = fx.skip(&[("TMPDIR", &t)]);
    assert!(!r.text.contains("skipped as proven"), "skipped: {}", r.text);
    let why = format!("TMPDIR ({t}) is inside the CDO workspace");
    assert!(r.text.contains(&why), "{}", r.text);
}

/// ⟨TLS-524⟩ In a whole run every cargo call that may build has an in-flight record in the
/// build folder (a kill there resets it) and no test run has one (a kill there costs no
/// build). Each long stretch without cargo is followed by a build call: lib_cdo's second half,
/// and the impact phase after its warm-up. A build that failed keeps its record. Between the
/// folder check and the test build (seen from the gate's `od` call there; the speed build may
/// run there alone) there is no record either.
///
/// Proofs: `pass_listing` with plain `cargo` -> `-` at a listing; no `phase_fresh` in
/// `lib_tests` or `ir_cache_phase` -> the neighbour asserts; `heal_done` after a failed
/// call in `cargo_noted` or a failed test build -> the last asserts; no `heal_done` after `heal_target` -> `+ od`.
#[cfg(target_os = "linux")]
#[test]
fn every_build_is_noted_and_no_test_run_is() {
    let fx = Fx::new();
    let notes = || {
        let text = std::fs::read_to_string(fx.root.join("notes")).unwrap();
        std::fs::remove_file(fx.root.join("notes")).unwrap();
        text
    };
    let before = |calls: &str, call: &str| {
        let lines: Vec<&str> = calls.lines().filter(|l| !l.starts_with("IR ")).collect();
        let at = lines.iter().position(|l| l.contains(call));
        let at = at.unwrap_or_else(|| panic!("no {call}: {calls}"));
        lines[at - 1].to_owned()
    };
    let inflight = fx.repo().join("target/cdo/.heal-inflight");
    let bin = fx.root.join("stub/bin");
    let od = real("od", &bin);
    exe(
        &bin.join("od"),
        &format!(
            "#!/bin/sh\nn='?'; if [ -d '{d}' ]; then n=-; [ -z \"$(ls '{d}')\" ] || n=+; fi\n\
             echo \"$n od\" >> \"$STUB_FX/notes\"\nexec '{}' \"$@\"\n",
            od.display(),
            d = inflight.display()
        ),
    );
    fx.gate(&[], &[]).ok();
    let text = notes();
    assert!(text.lines().any(|l| l == "- od"), "{text}");
    let (mut builds, mut runs) = (0, 0);
    for line in text.lines() {
        let build = line.contains(" --no-run ");
        assert_eq!(line.starts_with('+'), build, "{line}\n{text}");
        builds += usize::from(build);
        runs += usize::from(!build && !line.ends_with(" od"));
    }
    assert!(builds > 8 && runs > 6, "{text}");
    let lib = "test --profile cdo --no-run -p al-sem --lib";
    assert_eq!(before(&fx.calls(), "--lib cdo -- "), lib);

    fx.reset_calls();
    fx.gate(&["--only", "impact"], &[]).ok();
    let calls = fx.calls();
    let own = "test --profile cdo --no-run --test cli";
    assert_eq!(before(&calls, "--test cli output_cdo::cdo_impact"), own);
    let warm = calls.lines().position(|l| l.starts_with("alsem analyze "));
    let last = calls.lines().collect::<Vec<_>>();
    let last = last.iter().rposition(|l| *l == own);
    assert!(warm.is_some() && warm < last, "{calls}");

    let left = || std::fs::read_dir(&inflight).unwrap().count();
    assert_eq!(left(), 0);
    let r = fx.gate(&["--only", "l4"], &[("STUB_FRESH_RC", "101")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert_eq!(left(), 1, "{}", r.text);
    // The next run resets the folder for it; its own test build fails.
    let r = fx.gate(&["--only", "l4"], &[("STUB_AT_BUILD", "exit 1")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("a build there was killed or crashed"),
        "{}",
        r.text
    );
    assert_eq!(left(), 1, "{}", r.text);
}

/// TLS-446: `--only impact` runs `output_cdo_impact` with the full gate's command. Nothing
/// filled the run's IR folder, so one `alsem analyze` does first (the impact rule wants
/// disk hits); after `output` in the same subset there is no such build. The pre-submit
/// record names the phase, a subset's and a full gate's alike.
///
/// Proofs: the warm-up asked only for a skipped output_cdo -> no `alsem analyze` call; asked
/// always -> one after `output` too; the full gate's record without the impact phase -> the
/// last assert.
#[test]
fn only_impact_warms_the_ir_folder_and_is_recorded() {
    let fx = Fx::new();
    let cmd = "test --profile cdo --test cli output_cdo::cdo_impact";
    let warm_ups = |calls: &str| {
        calls
            .lines()
            .take_while(|l| *l != cmd)
            .filter(|l| l.starts_with("alsem analyze "))
            .count()
    };
    let presubmit = || {
        let mut files = std::fs::read_dir(fx.root.join("presubmit")).unwrap();
        std::fs::read_to_string(files.next().unwrap().unwrap().path()).unwrap()
    };
    let r = fx.gate(&["--only", "impact"], &[]).ok();
    assert!(r.text.contains("PASS (SUBSET --only impact:"), "{}", r.text);
    let calls = fx.calls();
    assert!(calls.lines().any(|l| l == cmd), "{calls}");
    assert_eq!(warm_ups(&calls), 1, "{calls}");
    assert!(!calls.contains("--skip output_cdo::cdo_impact"), "{calls}");
    assert_eq!(presubmit(), "output_cdo_impact\n");

    fx.reset_calls();
    fx.gate(&["--only", "output,impact"], &[]).ok();
    let calls = fx.calls();
    assert!(calls.lines().any(|l| l == cmd), "{calls}");
    assert_eq!(warm_ups(&calls), 0, "{calls}");

    // A checkout with an untracked file lists no executables: the warm-up runs the
    // build folder's `alsem`.
    fx.reset_calls();
    let new = fx.repo().join("new.txt");
    write(&new, "x\n");
    let build = "mkdir -p target/cdo && cp \"$fx/stub/exe/alsem\" target/cdo/alsem";
    fx.gate(&["--only", "impact"], &[("STUB_AT_BUILD", build)])
        .ok();
    let calls = fx.calls();
    assert_eq!(warm_ups(&calls), 1, "{calls}");
    std::fs::remove_file(&new).unwrap();

    std::fs::remove_dir_all(fx.root.join("presubmit")).unwrap();
    fx.record();
    assert!(
        presubmit().lines().any(|l| l == "output_cdo_impact"),
        "{}",
        presubmit()
    );
}

/// Section 10: the command is keyed at the phase's start, without the layout: a
/// serial run's records serve the parallel layout, lib_cdo's too (⟨TLS-322⟩ it runs
/// at 2 threads in both; the lane-2 phases' `nice` is not in their command); and
/// `output_cdo`'s command is the same under `--only output` and the full gate (a
/// subset's record serves a full run), whose impact phase then gets the IR warm-up.
///
/// Planned proofs: the layout line added to every command -> the lane-2 phases
/// run, and the subset's record does not serve output_cdo (red); no warm-up
/// -> no `alsem analyze` call (red).
#[test]
fn command_is_keyed_at_its_phase() {
    let fx = Fx::new();
    fx.record();
    let mem = fx.root.join("mem");
    write(&mem.join("meminfo"), "MemAvailable: 30720000 kB\n");
    write(&mem.join("memory.max"), "max\n");
    write(&mem.join("memory.events"), "oom_kill 0\n");
    let r = fx.skip(&[
        ("CDO_GATE_LAYOUT", "parallel"),
        ("CDO_GATE_MEMINFO", mem.join("meminfo").to_str().unwrap()),
        ("CDO_GATE_CGROUP", mem.to_str().unwrap()),
        ("CDO_GATE_LANE2_CPUS", "0"),
    ]);
    assert!(
        r.text.contains("layout: parallel: "),
        "precondition, the layout: {}",
        r.text
    );
    assert_eq!(r.skipped(), all(), "{}", r.text);
    // A subset's record (a pass folder of its own) serves the full gate.
    let fresh = fx.root.join("pass-subset");
    let fp = fresh.to_str().unwrap();
    let r = fx.gate(&["--only", "output"], &[("CDO_PASS_DIR", fp)]).ok();
    assert!(r.text.contains(": 1 phase(s)"), "{}", r.text);
    fx.reset_calls();
    let r = fx.skip(&[("CDO_PASS_DIR", fp)]);
    assert_eq!(r.skipped(), of(&["output_cdo"]), "{}", r.text);
    let calls = fx.calls();
    let warm = calls
        .lines()
        .position(|l| l.starts_with("alsem analyze "))
        .unwrap_or_else(|| panic!("no warm-up: {calls}"));
    let impact = calls
        .lines()
        .position(|l| l.contains("--test cli output_cdo::cdo_impact"))
        .unwrap_or_else(|| panic!("no impact call: {calls}"));
    assert!(warm < impact, "{calls}");
    assert!(
        calls
            .lines()
            .nth(warm)
            .unwrap()
            .ends_with(&format!(" IR={}", r.logs().join("ir").display())),
        "{calls}"
    );
}

/// ⟨TLS-322⟩ A process killed for memory in the container during the run fails it, with
/// every phase green: the count is first read before the build and last read after the
/// end check (the run's last cargo call). A count that is gone or lower at the end fails
/// it too, and one missing at the start stops it before the build; a failed read is no
/// count, whatever it printed, and a failed `uname -s` is not "another system". No record
/// of either kind is written. The log file only serves `--summary=`: one that cannot be
/// written hides nothing, and a run with no final count, or stopped after it, never
/// replays as a pass (a whole one does). On a failed build a kill beats the host
/// suspend's VOID.
#[cfg(target_os = "linux")] // other systems have no count: the gate says so and goes on
#[test]
fn a_memory_kill_fails_the_run() {
    const KILLS: &str = "cdo-gate: FAIL: OUT OF MEMORY: 2 process(es) in this container were \
        killed for memory during this run. Re-run it. This is not a test failure; never score \
        it as one.";
    const UNJUDGED: &str = "cdo-gate: FAIL: this container's count of memory kills can't be judged";
    const NO_COUNT: &str = "cdo-gate: FAIL: this run did not reach its end, or has no final count of memory kills: not judged.";
    // A `cat` that prints memory.events whole, then runs `<it>.then` if there is one, and
    // fails while `<it>.fail` exists.
    let fixture = || {
        let fx = Fx::new();
        write(&fx.root.join("cg/memory.events"), "oom 9\noom_kill 3\n");
        let bin = fx.root.join("stub/bin");
        let cat = real("cat", &bin);
        exe(
            &bin.join("cat"),
            &format!(
                "#!/bin/sh\ncase \"$1\" in */cg/memory.events) '{0}' \"$1\" || exit; [ ! -e \"$1.then\" ] || sh \"$1.then\"; [ ! -e \"$1.fail\" ]; exit ;; esac\n\
                 exec '{0}' \"$@\"\n",
                cat.display()
            ),
        );
        fx
    };
    let replay_as = |code: i32, fx: &Fx, r: &Run| {
        let out = crate::clean_env::command("bash")
            .arg(fx.repo().join("scripts/cdo-gate"))
            .arg(format!("--summary={}", r.logs().display()))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(out.status.code(), Some(code), "{text}");
        text
    };
    let replay = |fx: &Fx, r: &Run| replay_as(1, fx, r);
    let run = |at: &str, act: &str| {
        let fx = fixture();
        let events = fx.root.join("cg/memory.events");
        let act = act.replace("EVENTS", events.to_str().unwrap());
        let sleep = fx.root.join("sleep.jsonl");
        write(&sleep, "");
        let r = fx.gate(
            &[],
            &[
                (
                    "CDO_GATE_CGROUP",
                    events.parent().unwrap().to_str().unwrap(),
                ),
                ("CDO_SLEEP_LOG", sleep.to_str().unwrap()),
                (at, &act),
            ],
        );
        (fx, r)
    };
    let kill = "printf 'oom 9\\noom_kill 5\\n' > 'EVENTS'";
    for (what, at, act, said) in [
        ("a kill in the end check", "STUB_AT_RECHECK", kill, KILLS),
        ("a kill in the build", "STUB_AT_BUILD", kill, KILLS),
        (
            "no count at the end",
            "STUB_AT_RECHECK",
            "rm 'EVENTS'",
            UNJUDGED,
        ),
        (
            "a lower count",
            "STUB_AT_RECHECK",
            "echo 'oom_kill 1' > 'EVENTS'",
            UNJUDGED,
        ),
        (
            "a read that fails after it printed",
            "STUB_AT_RECHECK",
            ": > 'EVENTS.fail'",
            UNJUDGED,
        ),
        (
            "a log file that cannot be written",
            "STUB_AT_RECHECK",
            "for d in \"$PWD\"/target/cdo-gate-logs/*/; do rm \"$d/memory-kill\"; mkdir \"$d/memory-kill\"; done; echo 'oom_kill 5' > 'EVENTS'",
            KILLS,
        ),
    ] {
        let (fx, r) = run(at, act);
        assert_eq!(r.code, Some(1), "{what}: {}", r.text);
        assert!(r.text.contains(said), "{what}: {}", r.text);
        assert_eq!(
            r.logs().join("memory-kill").is_file(),
            !what.starts_with("a log file"),
            "precondition, {what}"
        );
        assert!(
            !r.text.contains(" FAILED "),
            "{what}, no phase failed: {}",
            r.text
        );
        assert_eq!(fx.records(), [], "{what}: {}", r.text);
        assert!(!fx.root.join("presubmit").exists(), "{what}: {}", r.text);
        let again = if what.starts_with("a log file") {
            NO_COUNT
        } else {
            said
        };
        let text = replay(&fx, &r);
        assert!(text.contains(again), "{what}: {text}");
    }
    // A whole run with a clean count replays as it ended.
    let (fx, r) = run("STUB_AT_RECHECK", ":");
    assert_eq!(r.code, Some(0), "{}", r.text);
    let text = replay_as(0, &fx, &r);
    assert!(!text.contains("FAIL"), "{text}");
    // Every phase green, then the run ends before its last count, or right after a clean
    // one (its build folders' holder dies): the replay is no pass.
    for act in [
        format!("bash '{}' \"$PWD/target\"", crate::KILL_HOLDER),
        format!(
            "echo \"bash '{}' '$PWD/target'\" > 'EVENTS.then'",
            crate::KILL_HOLDER
        ),
    ] {
        let (fx, r) = run("STUB_AT_RECHECK", &act);
        assert_eq!(r.code, Some(2), "{act}: {}", r.text);
        assert_eq!(
            r.logs().join("memory.events.end").exists(),
            act.contains(".then"),
            "precondition, {act}: {}",
            r.text
        );
        let text = replay(&fx, &r);
        assert!(
            text.contains(NO_COUNT) && !text.contains(" FAILED "),
            "{act}: {text}"
        );
    }
    // A failed build in a window a host suspend overlapped: VOID, and with a kill FAIL.
    let suspend = "t=$(date -u +%Y-%m-%dT%H:%M:%SZ); printf '{\"suspended\":\"%s\",\"resumed\":\
        \"%s\",\"seconds\":0,\"kind\":\"suspend\"}\\n' \"$t\" \"$t\" >> \"$CDO_SLEEP_LOG\"";
    let (_fx, r) = run("STUB_AT_BUILD", &format!("{suspend}; exit 101"));
    assert_eq!(r.code, Some(66), "precondition, a VOID: {}", r.text);
    let (_fx, r) = run("STUB_AT_BUILD", &format!("{suspend}; {kill}; exit 101"));
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(r.text.contains(KILLS), "{}", r.text);
    assert!(!r.text.contains("cdo-gate: VOID\n"), "{}", r.text);
    // No count at the start, or no answer to what system this is: nothing is built.
    for what in ["no file", "a failed read", "a failed uname"] {
        let fx = fixture();
        let cg = fx.root.join("cg");
        match what {
            "no file" => std::fs::remove_file(cg.join("memory.events")).unwrap(),
            "a failed read" => write(&cg.join("memory.events.fail"), ""),
            _ => {
                let bin = fx.root.join("stub/bin");
                let uname = real("uname", &bin);
                exe(
                    &bin.join("uname"),
                    &format!(
                        "#!/bin/sh\n[ \"$1\" != -s ] || exit 1\nexec '{}' \"$@\"\n",
                        uname.display()
                    ),
                );
            }
        }
        let r = fx.gate(&[], &[("CDO_GATE_CGROUP", cg.to_str().unwrap())]);
        assert_eq!(r.code, Some(1), "{what}: {}", r.text);
        assert!(r.text.contains("nothing was built"), "{what}: {}", r.text);
        assert_eq!(fx.calls(), "", "{what}: {}", r.text);
    }
}

/// ⟨TLS-322⟩ lib_cdo's two runs use 2 threads in every layout and in a subset.
#[test]
fn lib_cdo_runs_at_two_threads_in_every_layout() {
    let fx = Fx::new();
    let mem = fx.root.join("mem");
    write(&mem.join("meminfo"), "MemAvailable: 62914560 kB\n");
    write(&mem.join("memory.max"), "max\n");
    write(&mem.join("memory.events"), "oom_kill 0\n");
    let (meminfo, cgroup) = (mem.join("meminfo"), mem.to_str().unwrap().to_string());
    let room = [
        ("CDO_GATE_MEMINFO", meminfo.to_str().unwrap()),
        ("CDO_GATE_CGROUP", cgroup.as_str()),
    ];
    for (args, layout, said) in [
        (&[][..], None, "layout: sequential: "),
        (
            &[],
            Some(("CDO_GATE_LAYOUT", "parallel")),
            "layout: parallel: ",
        ),
        (&[], Some(("CDO_GATE_SERIAL", "1")), "layout: serial: "),
        (&["--only", "lib"], None, "layout: subset "),
    ] {
        fx.reset_calls();
        let env: Vec<_> = room.into_iter().chain(layout).collect();
        let r = fx.gate(args, &env).ok();
        assert!(r.text.contains(said), "precondition {said}: {}", r.text);
        let calls = fx.calls();
        let threads: Vec<&str> = calls
            .lines()
            .filter(|l| l.contains(" --lib ") && !l.contains("--no-run") && !l.contains("--list"))
            .filter_map(|l| {
                l.split_whitespace()
                    .find(|w| w.starts_with("--test-threads"))
            })
            .collect();
        assert_eq!(threads, ["--test-threads=2"; 2], "{said}: {calls}");
    }
}

/// Section 10: `--only --skip-proven` exits 2; the output phases get the run's
/// own IR folder, empty at the start (`output_cdo` sees 0 entries, impact
/// sees what it left), deleted at the end and after a TERM; lib_cdo's second
/// run skips `cdo_gate_coverage_tests`.
///
/// Planned proofs: the `--only` refusal dropped -> exit 0 (red); the shared
/// folder (no `ALSEM_IR_CACHE_DIR`) -> no `IR <logs>/ir 0` call (red); the
/// `rm` dropped from `gate_exit` -> the folder is left (red); the `--skip
/// cdo_gate_coverage_tests` dropped -> red.
#[test]
fn flags_ir_folder_and_lib_filter() {
    let fx = Fx::new();
    let r = fx.gate(&["--only", "harness", "--skip-proven"], &[]);
    assert_eq!(r.code, Some(2), "{}", r.text);
    assert!(
        r.text.contains("--skip-proven does not go with --only"),
        "{}",
        r.text
    );
    let r = fx.gate(&[], &[]).ok();
    let ir = r.logs().join("ir");
    let calls = fx.calls();
    let irs: Vec<&str> = calls.lines().filter(|l| l.starts_with("IR ")).collect();
    assert_eq!(
        irs,
        [
            format!("IR {} 0", ir.display()),
            format!("IR {} 1", ir.display())
        ],
        "{calls}"
    );
    assert!(!ir.exists(), "the IR folder outlived the run");
    assert!(
        calls.lines().any(|l| l.contains("-p al-sem --lib cdo -- ")
            && l.contains(" --skip cdo_gate_coverage_tests ")),
        "{calls}"
    );
    // A TERM during output_cdo: the folder goes too.
    let mut cmd = crate::clean_env::command("bash");
    let started = fx.root.join("started");
    let wait = format!("touch '{}'; sleep 60", started.display());
    cmd.current_dir(fx.repo())
        .arg(fx.repo().join("scripts/cdo-gate"))
        .arg("--no-speed")
        .arg(fx.cdo().join("Cloud"))
        .env(
            "PATH",
            format!(
                "{}:{}",
                fx.root.join("stub/bin").display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("HOME", fx.root.join("home"))
        .env("CARGO_HOME", fx.root.join("cargo-home"))
        .env("TREE_SITTER_AL_PATH", fx.grammar())
        .env("CDO_PASS_DIR", fx.pass())
        .env("CDO_PRESUBMIT_DIR", fx.root.join("presubmit"))
        .env("CDO_SLOT_DIR", fx.root.join("slot"))
        .env("CDO_SLOT_MEM_MIN_GB", "0")
        .env("STUB_FX", &fx.root)
        .env("STUB_ON", "output_cdo:: --")
        .env("STUB_DO", &wait)
        .stdout(std::process::Stdio::piped());
    let child = cmd.spawn().unwrap();
    let t0 = std::time::Instant::now();
    while !started.exists() {
        assert!(t0.elapsed().as_secs() < 120, "output_cdo never started");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // SAFETY: TERM to the gate this test started, by its PID.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let logs = text
        .lines()
        .find_map(|l| l.strip_prefix("cdo-gate: logs in "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        !Path::new(logs).join("ir").exists(),
        "the IR folder outlived a TERM: {text}"
    );
}

/// Section 10 "map complete": every script a keyed script of section 2's
/// table runs or sources is a row of the table (`cdo-gate --pass-table`), and
/// cdo-gate runs no `nextest` (else `.config/` stops being inert). The two
/// checks are first shown to catch a planted case.
///
/// Planned proofs: a row removed from `pass_scripts_all` (awake-clock, which
/// cdo-slot sources) -> red; `nextest_in` always false -> the planted case
/// passes (red).
#[test]
fn script_map_is_complete() {
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let out = crate::clean_env::command("bash")
        .arg(scripts.join("cdo-gate"))
        .arg("--pass-table")
        .output()
        .unwrap();
    let table = String::from_utf8_lossy(&out.stdout).into_owned();
    let rows: Vec<(String, String)> = table
        .lines()
        .map(|l| {
            let (s, p) = l.split_once(' ').unwrap();
            (s.trim_start_matches("scripts/").to_string(), p.to_string())
        })
        .collect();
    assert!(!rows.is_empty(), "no table: {table}");
    let names: Vec<String> = std::fs::read_dir(&scripts)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    // The scripts `text` runs or sources: `<...)>/<name>` or `scripts/<name>`
    // in a line that is not a comment.
    let runs = |text: &str| -> Vec<String> {
        let mut out = vec![];
        for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            for n in &names {
                for pre in [")/", "scripts/"] {
                    let pat = format!("{pre}{n}");
                    if let Some(i) = line.find(&pat) {
                        let next = line[i + pat.len()..].chars().next();
                        if !next.is_some_and(|c| c.is_alphanumeric() || "._-".contains(c)) {
                            out.push(n.clone());
                        }
                    }
                }
            }
        }
        out
    };
    // A run of nextest (which reads .config/nextest.toml), not a path naming
    // the file (product_paths' case list does).
    let nextest_in = |text: &str| {
        text.lines().any(|l| {
            !l.trim_start().starts_with('#')
                && (l.contains("cargo nextest") || l.contains("cargo-nextest"))
        })
    };
    assert_eq!(
        runs("x=\"$(dirname \"$0\")/ci-steps\" # run"),
        ["ci-steps"],
        "the planted call"
    );
    assert!(nextest_in("cargo nextest run"), "the planted nextest");
    let listed = |n: &str| rows.iter().any(|(s, _)| s == n);
    for (s, phases) in &rows {
        if phases == "none" {
            continue;
        }
        let text = std::fs::read_to_string(scripts.join(s)).unwrap();
        for n in runs(&text) {
            assert!(
                listed(&n),
                "scripts/{s} runs scripts/{n}, which section 2's table (cdo-gate's pass_scripts_*) does not list"
            );
        }
    }
    let gate = std::fs::read_to_string(scripts.join("cdo-gate")).unwrap();
    assert!(
        !nextest_in(&gate),
        "cdo-gate runs nextest: .config/ is no longer inert (pass_in)"
    );
    // A floor on the table's size, after the per-script check (review r3,
    // Fable P3-1): a missing row must fail there, by name, not here.
    assert!(rows.len() >= 8, "{table}");
}

/// Section 4's guard: every environment name the Rust sources read by a
/// literal (`var(` or `var_os(` with a quoted all-caps name) is refused, keyed or on the
/// allow list below, each with its reason. It cannot see a name built at run
/// time or read through an `env::vars()` loop (host risk, section 8).
///
/// Planned proof: the `L4_` prefix dropped from `pass_refused_re` ->
/// `L4_CANONICAL_DUMP` is unclassified (red).
#[test]
fn env_names_are_classified() {
    const ALLOWED: &[(&str, &str)] = &[
        ("PATH", "the host's tools (host risk)"),
        (
            "CARGO_MANIFEST_DIR",
            "read by a build script only: cargo sets it there to the package's folder, so a caller's value never gets in",
        ),
        ("HOME", "the per-user config is keyed by content"),
        ("BASH_ENV", "a test that clears it for its children"),
        ("CDO_WS", "cdo-gate sets it (the workspace is keyed)"),
        ("ENFORCE_CDO_WS", "cdo-gate sets it"),
        ("GIT_DIR", "cdo-gate unsets git's repository variables"),
        ("TREE_SITTER_AL_PATH", "the grammar clone is keyed"),
        ("PACK_BENCH_WS", "a bench, in no phase"),
        (
            "BCAPPS",
            "a checkout of Microsoft's source, for an ignored test, in no phase",
        ),
        (
            "UPDATE_EXPECTED",
            "a snippet in a string literal (tests/cli/regen_atomic_writes.rs), never read",
        ),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut names = std::collections::BTreeSet::new();
    let mut stack: Vec<PathBuf> = ["src", "crates", "tests", "benches"]
        .iter()
        .map(|d| root.join(d))
        .collect();
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            for e in std::fs::read_dir(&p).unwrap() {
                stack.push(e.unwrap().path());
            }
        } else if p.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            for pre in ["var(\"", "var_os(\""] {
                for (i, _) in text.match_indices(pre) {
                    let rest = &text[i + pre.len()..];
                    let Some(end) = rest.find('"') else { continue };
                    let name = &rest[..end];
                    if rest[end..].starts_with("\")")
                        && name.len() >= 3
                        && name
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                    {
                        names.insert(name.to_string());
                    }
                }
            }
        }
    }
    assert!(names.contains("ALSEM_IR_CACHE"), "the scan found {names:?}");
    let out = crate::clean_env::command("bash")
        .arg(root.join("scripts/cdo-gate"))
        .arg("--env-class")
        .args(&names)
        .arg("L4_PLANTED")
        .args(["RUST_TEST_PLANTED", "NEXTEST_PLANTED", "RUST_TEST_THREADS"])
        .output()
        .unwrap();
    let classes = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(classes.contains("L4_PLANTED refused\n"), "{classes}");
    // ⟨TLS-384⟩ Any test-runner control is refused unless keyed by exact name.
    // Proof: `pass_is_keyed_env` dropped from `pass_env_class` ->
    // `RUST_TEST_THREADS refused` (red).
    for line in [
        "RUST_TEST_PLANTED refused",
        "NEXTEST_PLANTED refused",
        "RUST_TEST_THREADS keyed",
    ] {
        assert!(classes.contains(&format!("{line}\n")), "{line}: {classes}");
    }
    // ⟨TLS-507⟩ land sets it for every landing: refused or keyed, no landing would skip a phase.
    // Breaks: `KRAKEN_BOARD` in `pass_keyed_env`; `KRAKEN_|` in `pass_refused_re`.
    let out = crate::clean_env::command("bash")
        .arg(root.join("scripts/cdo-gate"))
        .args(["--env-class", "KRAKEN_BOARD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "KRAKEN_BOARD other\n");
    let other: Vec<&str> = classes
        .lines()
        .filter_map(|l| l.strip_suffix(" other"))
        .collect();
    let unclassified: Vec<&&str> = other
        .iter()
        .filter(|n| !ALLOWED.iter().any(|(a, _)| a == *n))
        .collect();
    assert!(
        unclassified.is_empty(),
        "read by the Rust sources, neither refused nor keyed by cdo-gate --skip-proven, nor \
         allowed here: {unclassified:?}"
    );
    for (a, _) in ALLOWED {
        assert!(names.contains(*a), "a stale allow-list entry: {a}");
    }
}

/// ⟨TLS-323⟩ The full gate on a machine approved for timed runs, off x86-64 and in a small
/// container: the speed phase's build ends before the test build starts, both with the
/// entry's jobs, and a gate that passed with a speed PASS writes the proof `--may-publish`
/// reads: the base, entry, machine and grammar its own speed.json names, for its clean tree.
/// A result without a PASS or a grammar, `--no-speed`, a dirty tree: no proof. A failed speed
/// build fails the gate. On x86-64 the two builds run side by side, and ⟨TLS-330⟩ the same
/// rules write its proof, with the fixed entry `x86_64` (its speed.json names no machine).
#[cfg(target_os = "linux")]
#[test]
fn laptop_gate_builds_in_turn_and_proves_its_speed_pass() {
    let fx = Fx::new();
    let repo = fx.repo();
    // `--timed-host` is the real cdo-speed's; a build waits up to STUB_WAIT x 0.1 s for the
    // test build to start beside it; a timing writes STUB_JSON, after waiting up to
    // STUB_SAMPLED x 0.1 s for a memory sample without the gate's share.
    std::fs::rename(
        repo.join("scripts/cdo-speed"),
        repo.join("scripts/cdo-speed.real"),
    )
    .unwrap();
    exe(
        &repo.join("scripts/cdo-speed"),
        r#"#!/bin/bash
case " $* " in
*' --timed-host '*) exec python3 "$0.real" --timed-host ;;
*' --build-only '*)
    beside=no
    for ((i = 0; i < STUB_WAIT; i++)); do
        grep -q -e --no-run "$STUB_FX/calls" 2>/dev/null && { beside=yes; break; }
        sleep 0.1
    done
    echo "speed build: beside=$beside jobs=${CARGO_BUILD_JOBS:-none}" >> "$STUB_FX/order"
    exit "${STUB_SPEED_BUILD_RC:-0}" ;;
esac
while [ "$1" != --out ]; do shift; done
mkdir -p "$2"
t0=$(date +%s)
for ((i = 0; i < ${STUB_SAMPLED:-0}; i++)); do
    # The phase must end in a later second than the sample.
    awk -v t="$t0" '$3 == "?" && $1 >= t { f = 1 } END { exit !f }' \
        "$(dirname "$2")/memory.timeline" && { sleep 1.1; break; }
    sleep 0.1
done
printf '%s\n' "$STUB_JSON" > "$2/${STUB_NAME:-speed.json}"
echo "cdo-speed: PASS"
"#,
    );
    let entry = crate::timed_host::entry("open", "q-1");
    write(&repo.join("scripts/timed-hosts"), &format!("[{entry}]\n"));
    commit(&repo, "approve");
    let rev = |what: &str| {
        let out = crate::git::run(&repo, &["rev-parse", what]).stdout;
        String::from_utf8(out).unwrap().trim().to_owned()
    };
    let (base, blob) = (rev("master"), rev("master:scripts/timed-hosts"));
    crate::git::run(&repo, &["checkout", "-qb", "lane"]);
    fx.edit("src/x.rs", "// product\n");
    let tree = rev("HEAD^{tree}");

    write(&fx.root.join("cg/memory.events"), "oom_kill 0\n");
    write(&fx.root.join("cg/memory.max"), "17179869184\n");
    let cg = fx.root.join("cg").display().to_string();
    // Not the clone's commit: the proof says what cdo-speed says.
    // ⟨TLS-357⟩ Each side's own: `<base's>/<head's>`.
    let (gb, gh) = ("c".repeat(40), "d".repeat(40));
    let built_with = format!("{gb}/{gh}");
    // speed.json's shape (⟨TLS-361⟩ `grammars` only, both sides).
    let grammars = format!(r#""grammars": {{"base": "{gb}", "head": "{gh}"}}"#);
    let json = |verdict: &str| {
        format!(
            r#"{{"verdict": "{verdict}", "base": "{base}", {grammars}, "test_hooks": [], "timed_host":{{"machine": "host:test", "blob": "{blob}"}}}}"#
        )
    };
    let gate = |machine: &str, args: &[&str], more: &[(&str, &str)]| {
        let _ = std::fs::remove_file(fx.root.join("order"));
        let _ = std::fs::remove_dir_all(repo.join(".git/speed-passed"));
        fx.reset_calls();
        let wait = if machine == "x86_64" { "600" } else { "20" };
        let pass = json("PASS");
        let mut env = vec![
            ("KRAKEN_TARGET", "host:test"),
            ("CDO_GATE_CGROUP", cg.as_str()),
            ("STUB_WAIT", wait),
            ("STUB_JSON", &pass),
            (
                "STUB_AT_BUILD",
                "echo \"test build: jobs=${CARGO_BUILD_JOBS:-none} $*\" >> \"$STUB_FX/order\"",
            ),
        ];
        env.extend_from_slice(more);
        let r = fx.run_on(Some(machine), &repo, &fx.cdo().join("Cloud"), args, &env);
        let order = std::fs::read_to_string(fx.root.join("order")).unwrap_or_default();
        let proof = std::fs::read_to_string(repo.join(".git/speed-passed").join(&tree));
        (r, order, proof.unwrap_or_default())
    };

    // ⟨TLS-516, TLS-524⟩ The test build in a small container: the dependencies and the lib with
    // `jobs`, the other test programs with one compiler at a time, then the lib's test program
    // alone with `jobs` again. Elsewhere one command.
    let others = "test --profile cdo --no-run --test program_resolve_harness --test lsp \
                  --test l4_summary_differential --test cli -p al-sem";
    let whole = format!("{others} --lib\n");
    let first = |jobs: u32| {
        format!(
            "test build: jobs={jobs} test --profile cdo --no-run -p al-sem --test l4_summary_differential\n"
        )
    };
    let in_steps = |jobs: u32| {
        format!(
            "{}test build: jobs=1 {others}\ntest build: jobs={jobs} test --profile cdo --no-run -p al-sem --lib\n",
            first(jobs)
        )
    };

    let (r, order, proof) = gate("aarch64", &[], &[]);
    let r = r.ok();
    let speed_first = "speed build: beside=no jobs=2\n";
    assert_eq!(order, speed_first.to_owned() + &in_steps(2), "{}", r.text);
    let want = format!(
        "speed-passed base={base} tree={tree} entry={blob} host=host:test grammar={built_with}\n"
    );
    assert_eq!(proof, want, "{}", r.text);

    // ⟨TLS-516⟩ The caller's own smaller number of jobs counts, a larger or unclear one does
    // not, and the summary says each build's.
    for (mine, used) in [("1", 1), ("9", 2), ("default", 2)] {
        let (r, order, _) = gate("aarch64", &[], &[("CARGO_BUILD_JOBS", mine)]);
        let r = r.ok();
        assert!(
            order.ends_with(&in_steps(used)),
            "{mine}: {order}: {}",
            r.text
        );
        let said = format!(
            "build jobs: the test build {used} (1 for large test programs other than the lib's), the speed build {used}\n"
        );
        assert!(r.text.contains(&said), "{mine}: {}", r.text);
    }
    write(&fx.root.join("big/memory.events"), "oom_kill 0\n");
    write(&fx.root.join("big/memory.max"), "51539607552\n");
    let big = fx.root.join("big").display().to_string();
    let (r, order, _) = gate("aarch64", &["--no-speed"], &[("CDO_GATE_CGROUP", &big)]);
    let r = r.ok();
    assert_eq!(order, format!("test build: jobs=2 {whole}"), "{}", r.text);
    // A failed step fails the gate, and the next never starts.
    let all = in_steps(2);
    let ends: Vec<usize> = all.match_indices('\n').map(|(i, _)| i + 1).collect();
    assert_eq!(ends.len(), 3, "{all}");
    for (step, end) in ends.iter().enumerate() {
        let fails = format!(
            "echo \"test build: jobs=$CARGO_BUILD_JOBS $*\" >> \"$STUB_FX/order\"; \
             [ $(wc -l < \"$STUB_FX/order\") -le {step} ] || exit 101"
        );
        let (r, order, _) = gate("aarch64", &["--no-speed"], &[("STUB_AT_BUILD", &fails)]);
        assert_eq!(r.code, Some(1), "{}", r.text);
        assert_eq!(order, all[..*end], "{}", r.text);
    }
    // ⟨TLS-524⟩ A subset builds only what it needs: no lib test here, no other target there.
    let small = first(2);
    let one = "test build: jobs=1 test --profile cdo --no-run --test l4_summary_differential\n";
    let lib = "test build: jobs=2 test --profile cdo --no-run -p al-sem --lib\n";
    for (only, rest) in [("l4", one), ("lib", lib)] {
        let (r, order, _) = gate("aarch64", &["--only", only], &[]);
        assert_eq!(order, format!("{small}{rest}"), "{only}: {}", r.text);
    }
    // ⟨TLS-516⟩ The memory record covers the build and the speed timing, and only in the timing
    // it lacks the gate's own share. (A sample every 2 s: each build and the phase take 5 s.)
    if std::fs::read_to_string("/sys/fs/cgroup/memory.stat").is_ok() {
        let slow = [
            ("STUB_SAMPLED", "200"),
            ("STUB_AT_BUILD", "sleep 5"),
            ("STUB_ON", "program_resolve_harness"),
            ("STUB_DO", "sleep 5"),
        ];
        let r = gate("aarch64", &[], &slow).0.ok();
        // Not the summary's line for speed: a sample from just before the timing, in its first
        // second, may be that phase's peak.
        let timeline = std::fs::read_to_string(r.logs().join("memory.timeline")).unwrap();
        assert!(timeline.lines().any(|l| l.ends_with(" ?")), "{timeline}");
        for phase in ["build", "program_resolve_harness"] {
            let head = format!("cdo-gate:   memory {phase} ");
            let line = r.text.lines().find(|l| l.starts_with(&head));
            let line = line.unwrap_or_else(|| panic!("no memory line for {phase}: {}", r.text));
            let share = line
                .split("the gate")
                .nth(1)
                .and_then(|s| s.split(" MiB").next());
            let share = share.unwrap_or_else(|| panic!("no sample: {line}")).trim();
            assert!(share.parse::<u64>().is_ok(), "{line}");
        }
    }

    let unstable = json("HOST UNSTABLE");
    let no_grammar = json("PASS").replace(&grammars, r#""grammars": null"#);
    let unsaid = json("PASS").replace("\"test_hooks\": [], ", "");
    // ⟨TLS-357⟩ One grammar for both sides (the old shape, no `grammars`) proves nothing now.
    let one_grammar = json("PASS").replace(&grammars, &format!(r#""grammar": "{gh}""#));
    let no_proof: [(&[&str], (&str, &str)); 6] = [
        (&[], ("STUB_JSON", &unstable)),
        (&[], ("STUB_JSON", &no_grammar)),
        (&[], ("STUB_JSON", &one_grammar)),
        (&[], ("STUB_JSON", &unsaid)),
        (&[], ("STUB_NAME", "speed-trial.json")),
        (&["--no-speed"], ("STUB", "1")),
    ];
    for (args, env) in no_proof {
        let (r, _, proof) = gate("aarch64", args, &[env]);
        let r = r.ok();
        assert_eq!(proof, "", "{args:?} {env:?}: {}", r.text);
    }

    let (r, order, proof) = gate("aarch64", &[], &[("STUB_SPEED_BUILD_RC", "69")]);
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(order.contains("test build"), "{}", r.text);
    assert_eq!(proof, "", "{}", r.text);

    let plain = |verdict: &str| {
        format!(r#"{{"verdict": "{verdict}", "base": "{base}", {grammars}, "test_hooks": []}}"#)
    };
    let pass = plain("PASS");
    let (r, order, proof) = gate("x86_64", &[], &[("STUB_JSON", &pass)]);
    let r = r.ok();
    assert!(
        order.contains("speed build: beside=yes jobs=none\n"),
        "{order}: {}",
        r.text
    );
    let want = format!(
        "speed-passed base={base} tree={tree} entry=x86_64 host=x86_64 grammar={built_with}\n"
    );
    assert_eq!(proof, want, "{}", r.text);
    // Nor with a test hook that changes what cdo-speed judges; the line names it.
    let hook = "CDO_SPEED_WARM_MIN_SECONDS";
    let hooked = pass.replace("[]", &format!("[\"{hook}\"]"));
    let (r, _, proof) = gate("x86_64", &[], &[("STUB_JSON", &hooked)]);
    let r = r.ok();
    assert_eq!(proof, "", "{}", r.text);
    assert!(
        r.text.contains(&format!("or test hooks set ({hook})")),
        "{}",
        r.text
    );
    // No proof without a timing that passed.
    let (fail, void) = (plain("FAIL"), plain("VOID"));
    let no_proof: [(&[&str], &str); 3] = [(&[], &fail), (&[], &void), (&["--no-speed"], &pass)];
    for (args, json) in no_proof {
        let (r, _, proof) = gate("x86_64", args, &[("STUB_JSON", json)]);
        let r = r.ok();
        assert_eq!(proof, "", "{args:?} {json}: {}", r.text);
    }

    write(&repo.join("new"), "x\n");
    let (r, _, proof) = gate("aarch64", &[], &[]);
    let r = r.ok();
    assert_eq!(proof, "", "a dirty tree: {}", r.text);
}

/// Section 9: only scripts/land passes `--skip-proven` (cdo-gate defines it).
///
/// Planned proof: `--skip-proven` added to a ci-steps line -> red.
#[test]
fn only_land_passes_skip_proven() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = crate::git::run(root, &["ls-files", "scripts", ".github"]);
    let files = String::from_utf8(out.stdout).unwrap();
    let with: Vec<&str> = files
        .lines()
        .filter(|f| {
            std::fs::read_to_string(root.join(f)).is_ok_and(|t| t.contains("--skip-proven"))
        })
        .collect();
    // gate-inert only names the flag in its verdict line.
    assert_eq!(
        with,
        ["scripts/cdo-gate", "scripts/gate-inert", "scripts/land"]
    );
}

/// ⟨TLS-385⟩ This run's one end line of the inputs report.
fn end_of(fx: &Fx, r: &Run) -> serde_json::Value {
    let end = report_lines(fx, r, "end");
    assert_eq!(end.len(), 1, "one end line: {end:?}\n{}", r.text);
    end[0].clone()
}

/// ⟨TLS-376⟩ This run's lines of the inputs report (`event`: `start`, `phase` or `end`).
fn report_lines(fx: &Fx, r: &Run, event: &str) -> Vec<serde_json::Value> {
    let run = r.logs().to_string_lossy().into_owned();
    let text = std::fs::read_to_string(fx.pass().join("inputs-report.jsonl")).unwrap_or_default();
    text.lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).expect(l))
        .filter(|v| v["run"] == run.as_str() && v["event"] == event)
        .collect()
}

/// ⟨TLS-376⟩ This run's phase lines of the inputs report, by phase.
fn report_of(fx: &Fx, r: &Run) -> std::collections::BTreeMap<String, serde_json::Value> {
    report_lines(fx, r, "phase")
        .into_iter()
        .map(|v| (v["phase"].as_str().unwrap().to_string(), v))
        .collect()
}

/// ⟨TLS-376⟩ The phases this run's report says the inputs key would have skipped.
fn would_skip(fx: &Fx, r: &Run) -> Vec<String> {
    let rep = report_of(fx, r);
    assert_eq!(
        rep.len(),
        PHASES.len(),
        "one line per phase: {rep:?}\n{}",
        r.text
    );
    PHASES
        .iter()
        .filter(|p| rep[**p]["would_skip"] == true)
        .map(|p| p.to_string())
        .collect()
}

/// ⟨TLS-376⟩ The inputs key (report only): a second checkout of the same tree, with
/// other executable bytes, would skip every phase on it, yet runs every phase (real
/// skipping stays on identical bytes). Its report says where (the designated land
/// worktree), that the record came from the lane, and which executables differ.
/// Every record holds no checkout path in its key lines, and keeps its command. A
/// cargo config above every checkout is shared (a deeper third checkout matches
/// too); one above only that checkout makes it miss. Each run writes a start line.
///
/// Planned proofs: `pass_ictx` keeping the cargo-config `none` lines (which name
/// the checkout) -> the second checkout would skip nothing (red); the real skip
/// taken from the inputs record -> the second checkout skips (red); `pass_where`
/// always `lane` -> red; the `cmd` line dropped from `pass_ikey_lines` -> red;
/// `pass_ictx` writing every config line as `<checkout>/...` -> the deeper config
/// is not seen (red).
#[test]
fn inputs_key_reports_across_checkouts_and_never_skips() {
    let fx = Fx::new();
    write(&fx.root.join(".cargo/config.toml"), "[build]\n");
    let r = fx.gate(&[], &[]).ok();
    assert!(would_skip(&fx, &r).is_empty(), "no record yet: {}", r.text);
    let start = report_lines(&fx, &r, "start");
    assert_eq!(start.len(), 1, "one start line: {start:?}");
    assert_eq!(
        start[0]["no_key_why"],
        serde_json::Value::Null,
        "{}",
        start[0]
    );
    for (p, v) in report_of(&fx, &r) {
        assert_eq!(v["where"], "lane", "{p}: {v}");
        assert_eq!(v["mode"], "full", "{p}: {v}");
        assert_eq!(v["result"], "pass", "{p}: {v}");
        // ⟨TLS-385⟩ Known at the run's end only: in its end line.
        assert_eq!(v["run_rc"], serde_json::Value::Null, "{p}: {v}");
        assert_eq!(v["inputs_moved"], serde_json::Value::Null, "{p}: {v}");
        assert_eq!(
            v["mismatch"],
            serde_json::Value::Null,
            "not judged: {p}: {v}"
        );
        assert!(
            v["ikey"].as_str().is_some_and(|k| k.len() == 64),
            "{p}: {v}"
        );
    }
    // Each phase's inputs record: no checkout path in it, and its command.
    let end = end_of(&fx, &r);
    assert_eq!(end["run_rc"], 0, "{end}");
    assert_eq!(end["inputs_moved"], false, "{end}");
    assert_eq!(end["dropped"], 0, "{end}");
    assert_eq!(end["phases"], serde_json::json!(PHASES), "{end}");
    for p in PHASES {
        let dir = fx.pass().join("inputs").join(p);
        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "{p}: {files:?}");
        let rec = std::fs::read_to_string(&files[0]).unwrap();
        let repo = fx.repo().to_string_lossy().into_owned();
        assert!(
            !rec.lines()
                .filter(|l| !l.starts_with("time="))
                .any(|l| l.contains(&repo)),
            "{p}: {rec}"
        );
        assert!(
            rec.lines().any(|l| l.starts_with("ctxline cmd ")),
            "{p}: {rec}"
        );
        assert!(
            rec.lines()
                .any(|l| l.starts_with("test:") || l.starts_with("bin:")),
            "{p}: {rec}"
        );
    }
    let tree = report_of(&fx, &r)["lsp"]["tree"].clone();

    // Another checkout of the tree, designated as land's, with another lsp.
    let b = fx.root.join("another-checkout-with-a-longer-path");
    crate::git::run(
        &fx.repo(),
        &["worktree", "add", "-q", "--detach", b.to_str().unwrap()],
    );
    write(
        &fx.repo().join(".git/alsem-designated"),
        &format!("land-worktree={}\n", b.display()),
    );
    fx.set_exe("lsp", "stub lsp v2\n");
    let r = fx.run_in(&b, &["--skip-proven"], &[]).ok();
    assert!(
        r.skipped().is_empty(),
        "real skipping stays on bytes: {}",
        r.text
    );
    assert_eq!(would_skip(&fx, &r), all(), "{}", r.text);
    for (p, v) in report_of(&fx, &r) {
        assert_eq!(v["where"], "land", "{p}: {v}");
        assert_eq!(v["record"]["where"], "lane", "{p}: {v}");
        assert_eq!(v["record"]["tree"], tree, "{p}: {v}");
        assert_eq!(v["mismatch"], false, "{p}: {v}");
        assert_eq!(v["bins_same"], p != "lsp", "{p}: {v}");
    }
    assert!(
        r.text
            .contains("cdo-gate:   lsp: inputs key matched (record: time="),
        "{}",
        r.text
    );

    // A deeper third checkout, under the same config: it matches too.
    let c = fx.root.join("deep/er/third");
    crate::git::run(
        &fx.repo(),
        &["worktree", "add", "-q", "--detach", c.to_str().unwrap()],
    );
    let r = fx.run_in(&c, &[], &[]).ok();
    assert_eq!(would_skip(&fx, &r), all(), "{}", r.text);
    // The same config text moved to a folder nearer that checkout: it misses (paths
    // in a cargo config resolve from where it sits).
    std::fs::remove_file(fx.root.join(".cargo/config.toml")).unwrap();
    write(&fx.root.join("deep/.cargo/config.toml"), "[build]\n");
    let r = fx.run_in(&c, &[], &[]).ok();
    assert!(would_skip(&fx, &r).is_empty(), "{}", r.text);
}

/// ⟨TLS-376⟩ Each input of the inputs key, changed alone, makes it miss: a product
/// file, Cargo.lock, the grammar commit, rustc, cc, a cargo config above the
/// checkout, CARGO_HOME's config, the al-sem user config, the CDO workspace HEAD,
/// an `.app` byte, a keyed env value. A refused build env name gives no key.
/// Before them, a re-run with nothing changed would skip every phase.
///
/// Planned proofs: each line dropped from `pass_ictx` (grammar, rustc, cc,
/// cargo-config, cargo-home, al-sem-config, workspace, app, env) or `in=` from
/// `pass_ikey_lines` -> its sub-case would skip (red).
#[test]
fn inputs_key_misses_on_each_input() {
    let fx = Fx::new();
    fx.gate(&[], &[]).ok();
    let r = fx.gate(&[], &[]).ok();
    assert_eq!(would_skip(&fx, &r), all(), "nothing changed: {}", r.text);
    let miss = |what: &str, env: &[(&str, &str)]| {
        let r = fx.gate(&[], env).ok();
        assert!(would_skip(&fx, &r).is_empty(), "{what}: {}", r.text);
        // Recorded: the next case starts from a matching record.
        let r = fx.gate(&[], env).ok();
        assert_eq!(would_skip(&fx, &r), all(), "{what}, again: {}", r.text);
    };
    fx.edit("src/x.rs", "fn y() {}\n");
    miss("a product file", &[]);
    write(&fx.repo().join("Cargo.lock"), "lock v1\n");
    commit(&fx.repo(), "lock");
    miss("Cargo.lock added", &[]);
    fx.edit("Cargo.lock", "lock v2\n");
    miss("Cargo.lock", &[]);
    append(&fx.grammar().join("grammar.js"), "v2\n");
    commit(&fx.grammar(), "v2");
    miss("the grammar commit", &[]);
    miss("rustc", &[("STUB_RUSTC", "bbbb")]);
    miss("cc", &[("STUB_RUSTC", "bbbb"), ("STUB_CC", "stub cc 2.0")]);
    let env = [("STUB_RUSTC", "bbbb"), ("STUB_CC", "stub cc 2.0")];
    write(&fx.root.join(".cargo/config.toml"), "[build]\n");
    miss("a cargo config above the checkout", &env);
    write(&fx.root.join("cargo-home/config.toml"), "[net]\n");
    miss("CARGO_HOME's config", &env);
    write(&fx.root.join("home/.al-sem/config.json"), "{}\n");
    miss("the al-sem user config", &env);
    append(&fx.cdo().join("Cloud/x.al"), "// v2\n");
    commit(&fx.cdo(), "ws v2");
    miss("the CDO workspace HEAD", &env);
    append(&fx.cdo().join("Cloud/.alpackages/a.app"), "v2\n");
    miss("an .app byte", &env);
    miss(
        "a keyed env value",
        &[env[0], env[1], ("TZ", "Europe/Copenhagen")],
    );
    // A refused build env name: no key, said why.
    let r = fx.gate(&[], &[env[0], env[1], ("RUSTFLAGS", "-Cx")]).ok();
    for (p, v) in report_of(&fx, &r) {
        assert_eq!(v["ikey"], serde_json::Value::Null, "{p}: {v}");
        assert_eq!(v["would_skip"], false, "{p}: {v}");
        assert!(
            v["no_key_why"]
                .as_str()
                .is_some_and(|w| w.contains("RUSTFLAGS")),
            "{p}: {v}"
        );
    }
    // A tracked symlink out of the checkout, under a name git would quote: no key.
    // ⟨TLS-384⟩ The byte key's reason comes first now (any tracked symlink), with the
    // name unquoted (a NUL listing).
    std::os::unix::fs::symlink(fx.root.join("outside"), fx.repo().join("src/café")).unwrap();
    commit(&fx.repo(), "link");
    let r = fx.gate(&[], &env).ok();
    for (p, v) in report_of(&fx, &r) {
        assert_eq!(v["ikey"], serde_json::Value::Null, "{p}: {v}");
        assert_eq!(
            v["no_key_why"].as_str(),
            Some("a tracked symlink (its target is not keyed): src/café"),
            "{p}: {v}"
        );
    }
}

/// ⟨TLS-376⟩ A would-be skip that comes out different from its record is a mismatch:
/// another set of tests run, a failure, or an exit 0 with no test passed. The same
/// outcome is none. A later pass never replaces the first record.
///
/// Planned proofs: the outcome comparison dropped from the mismatch rule -> the
/// other-tests run reports no mismatch (red); `pass_outcome` digesting nothing
/// (counts only) -> red too; the `fail` rule dropped -> the failed run reports none
/// (red); the record replaced on a later pass -> the baseline re-run mismatches
/// (red); the zero-passed rule dropped -> that run reads `pass` (red).
#[test]
fn inputs_key_mismatch_on_another_outcome() {
    let fx = Fx::new();
    let tests = ("STUB_TESTS", "a::one b::two");
    fx.gate(&[], &[tests]).ok();
    let r = fx.gate(&[], &[tests]).ok();
    assert_eq!(would_skip(&fx, &r), all(), "{}", r.text);
    assert!(
        report_of(&fx, &r).values().all(|v| v["mismatch"] == false),
        "the same outcome: {}",
        r.text
    );
    // Another test name, the same counts.
    let other = ("STUB_TESTS", "a::one c::three");
    let r = fx.gate(&[], &[other]).ok();
    for (p, v) in report_of(&fx, &r) {
        assert_eq!(v["would_skip"], true, "{p}: {v}");
        assert_eq!(v["result"], "pass", "{p}: {v}");
        assert_eq!(v["mismatch"], true, "{p}: {v}");
    }
    assert!(
        r.text
            .contains("cdo-gate: INPUTS-KEY MISMATCH: lsp would have been skipped"),
        "{}",
        r.text
    );
    // That pass did not replace the record: the first outcome is still the baseline.
    let r = fx.gate(&[], &[tests]).ok();
    assert!(
        report_of(&fx, &r).values().all(|v| v["mismatch"] == false),
        "the first record stays: {}",
        r.text
    );
    // A failure where the record passed (the same tests otherwise).
    let r = fx.gate(&[], &[tests, ("STUB_FAIL", "--test lsp")]);
    assert_ne!(r.code, Some(0), "{}", r.text);
    let rep = report_of(&fx, &r);
    assert_eq!(rep["lsp"]["result"], "fail", "{}", r.text);
    assert_eq!(end_of(&fx, &r)["run_rc"], 1, "{}", r.text);
    assert_eq!(rep["lsp"]["would_skip"], true, "{}", r.text);
    assert_eq!(rep["lsp"]["mismatch"], true, "{}", r.text);
    assert_eq!(
        rep["l4_summary_differential"]["mismatch"], false,
        "{}",
        r.text
    );
    // Other tests, but a count with no line of its own: incomplete, not judged.
    let r = fx
        .gate(
            &[],
            &[
                other,
                ("STUB_ON", "--test lsp"),
                (
                    "STUB_DO",
                    "echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'",
                ),
            ],
        )
        .ok();
    let rep = report_of(&fx, &r);
    assert_eq!(rep["lsp"]["would_skip"], true, "{}", r.text);
    assert_eq!(rep["lsp"]["outcome_complete"], false, "{}", r.text);
    assert_eq!(
        rep["lsp"]["mismatch"],
        serde_json::Value::Null,
        "{}",
        r.text
    );
    assert_eq!(
        rep["l4_summary_differential"]["mismatch"], true,
        "{}",
        r.text
    );
    // Exit 0 with no test passed is a failure (TLS-10), so a mismatch.
    let r = fx.gate(
        &[],
        &[
            tests,
            ("STUB_ON", "--test lsp"),
            (
                "STUB_DO",
                "echo 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 0",
            ),
        ],
    );
    assert_ne!(r.code, Some(0), "{}", r.text);
    let rep = report_of(&fx, &r);
    assert_eq!(rep["lsp"]["result"], "fail", "{}", r.text);
    assert_eq!(rep["lsp"]["mismatch"], true, "{}", r.text);
}

/// ⟨TLS-385⟩ Each phase's report line is written as the phase ends: a gate stopped
/// (TERM) in its lsp phase keeps the lines of the three phases that ended before it
/// (output_cdo, output_cdo_impact, program_resolve_harness), and writes no line for
/// the phases after it and no end line.
///
/// Planned proof: `run_phase` no longer calling `pass_report_phase` (the end line's
/// step writes every line, as before) -> no phase line survives the stop (red).
#[test]
fn inputs_report_keeps_the_phases_of_a_stopped_run() {
    let fx = Fx::new();
    // The topmost process running cdo-gate (the gate itself, not a subshell) gets TERM.
    // Up from the stub through this fixture's gate processes only (the gate and its
    // subshells, all `bash <repo>/scripts/cdo-gate`); the last one is the gate. It
    // stops at the first other process, so it never reaches the test's own callers.
    let stop = "p=$PPID; top=; while [ \"$p\" -gt 1 ]; do \
        tr '\\0' ' ' </proc/$p/cmdline | grep -qF \"bash $STUB_FX/repo/scripts/cdo-gate \" || \
        { [ -z \"$top\" ] || break; }; \
        tr '\\0' ' ' </proc/$p/cmdline | grep -qF \"bash $STUB_FX/repo/scripts/cdo-gate \" && top=$p; \
        p=$(ps -o ppid= -p $p | tr -d ' '); done; [ -n \"$top\" ] && kill -TERM $top; sleep 5";
    let r = fx.gate(&[], &[("STUB_ON", "--test lsp"), ("STUB_DO", stop)]);
    assert_eq!(r.code, Some(130), "stopped: {}", r.text);
    assert_eq!(report_lines(&fx, &r, "start").len(), 1, "{}", r.text);
    assert_eq!(
        report_of(&fx, &r).into_keys().collect::<Vec<_>>(),
        ["output_cdo", "output_cdo_impact", "program_resolve_harness"],
        "{}",
        r.text
    );
    assert!(report_lines(&fx, &r, "end").is_empty(), "{}", r.text);
}

/// ⟨TLS-385⟩ No inputs key when a cargo config the key holds by its bytes names a file
/// or program it does not (or does not parse). Only the tables cargo applies to this
/// build are judged: a foreign triple's `linker` keeps the key, the host triple's
/// drops it, and so does any `[target.'cfg(...)']` one. (A config that sets
/// build.target stops the gate before any build: target_heal.)
///
/// Planned proofs: `pass_ikey_configs` not called -> the `paths` case keeps its key
/// (red); every `[target.*]` table skipped -> the host-triple and cfg cases keep their
/// key (red); every `[target.*]` table judged -> the foreign case loses its key (red).
#[test]
fn inputs_key_refuses_cargo_configs_that_name_files() {
    let fx = Fx::new();
    let config = fx.root.join(".cargo/config.toml");
    let check = |what: &str, text: &str, env: &[(&str, &str)], why: Option<&str>| {
        write(&config, text);
        let r = fx.gate(&[], env).ok();
        let rep = report_of(&fx, &r);
        assert_eq!(rep.len(), PHASES.len(), "{what}: {}", r.text);
        for (p, v) in rep {
            match why {
                None => assert!(v["ikey"].is_string(), "{what}: {p}: {v}"),
                Some(w) => {
                    assert_eq!(v["ikey"], serde_json::Value::Null, "{what}: {p}: {v}");
                    assert!(
                        v["no_key_why"].as_str().is_some_and(|s| s.contains(w)),
                        "{what}: {p}: {v}"
                    );
                }
            }
        }
    };
    let foreign = "[target.aarch64-unknown-linux-gnu]\nlinker = \"x\"\n";
    check("a foreign triple's linker", foreign, &[], None);
    check(
        "the host triple's linker",
        foreign,
        &[("STUB_HOST", "aarch64-unknown-linux-gnu")],
        Some("target.aarch64-unknown-linux-gnu.linker"),
    );
    check(
        "a cfg table",
        // (Not `runner`: cdo-gate refuses that key outright before any phase.)
        "[target.'cfg(windows)']\nlinker = \"x\"\n",
        &[],
        Some("target.cfg(windows).linker"),
    );
    check(
        "paths",
        "paths = [\"../x\"]\n",
        &[],
        Some("names files outside the key"),
    );
    check(
        "a [patch] table",
        "[patch.crates-io]\n",
        &[],
        Some(" patch"),
    );
    check(
        "a relative env path",
        "[env]\nALSEM_X = { value = \"x\", relative = true }\n",
        &[],
        Some("env.ALSEM_X"),
    );
    check(
        "an engine switch in [env]",
        "[env]\nALSEM_IR_CACHE = \"off\"\nALSEM_X = { value = \"on\" }\n",
        &[],
        None,
    );
    check(
        "a name no list holds",
        "[env]\nRANLIB = \"llvm-ranlib\"\n",
        &[],
        Some("env.RANLIB"),
    );
    check(
        "an engine switch naming a place",
        "[env]\nALSEM_IR_CACHE_DIR = \"c\"\n",
        &[],
        Some("env.ALSEM_IR_CACHE_DIR"),
    );
    check(
        "rustflags",
        "[build]\nrustflags = [\"-L\", \"/x\"]\n",
        &[],
        Some("build.rustflags"),
    );
    check(
        "a build-script override",
        "[target.x86_64-unknown-linux-gnu.openssl]\nrustc-link-search = [\"/x\"]\n",
        &[],
        Some("(a build-script override)"),
    );
    check(
        "a foreign build-script override",
        "[target.aarch64-unknown-linux-gnu.openssl]\nrustc-link-search = [\"/x\"]\n",
        &[],
        None,
    );
    check(
        "an [env] tool",
        "[env]\nCC = \"clang\"\n",
        &[],
        Some("env.CC"),
    );
    check(
        "a forced [env] value",
        "[env]\nALSEM_X = { value = \"x\", force = true }\n",
        &[],
        Some("env.ALSEM_X"),
    );
    check(
        "an [env] name that steers reads",
        "[env]\nALSEM_HOME = \"target\"\n",
        &[],
        Some("env.ALSEM_HOME"),
    );
    check(
        "an [env] path",
        "[env]\nALSEM_X = \"/opt/x\"\n",
        &[],
        Some("env.ALSEM_X"),
    );
    check(
        "the grammar in [env]",
        "[env]\nTREE_SITTER_AL_PATH = { value = \"g\", force = true }\n",
        &[],
        Some("env.TREE_SITTER_AL_PATH"),
    );
    // Started from a folder inside the checkout: cargo reads configs between it and
    // the top, which the key does not list.
    std::fs::remove_file(&config).unwrap();
    let top = fx.repo().to_string_lossy().into_owned();
    let r = fx
        .run_in(&fx.repo().join("src"), &[], &[("STUB_TOP", &top)])
        .ok();
    let rep = report_of(&fx, &r);
    assert_eq!(rep.len(), PHASES.len(), "{}", r.text);
    for (p, v) in rep {
        assert_eq!(v["ikey"], serde_json::Value::Null, "from src/: {p}: {v}");
        assert!(
            v["no_key_why"]
                .as_str()
                .is_some_and(|s| s.contains("not the checkout's top")),
            "from src/: {p}: {v}"
        );
    }
}

/// ⟨TLS-385⟩ A phase command that builds for another triple than the cargo configs
/// were judged for has no inputs key (fail closed); the judged triple, or no
/// `--target`, keeps it. No phase passes `--target` today, so this asks the guard
/// itself (`--ikey-target`, the function `pass_inputs_phase` calls).
///
/// Planned proof: `pass_ikey_target_why` comparing only the first `--target` -> the
/// two-target command keeps its key (red).
#[test]
fn inputs_key_refuses_a_phase_built_for_another_triple() {
    let why = |triple: &str, cmd: &str| {
        let out = crate::clean_env::command("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/cdo-gate"))
            .args(["--ikey-target", triple, cmd])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let host = "x86_64-unknown-linux-gnu";
    assert_eq!(why(host, "cargo test --profile cdo --test lsp"), "");
    assert_eq!(
        why(host, &format!("cargo test --target {host} --test lsp")),
        ""
    );
    assert_eq!(why(host, &format!("cargo test --target={host}")), "");
    for cmd in [
        "cargo test --target aarch64-apple-darwin --test lsp".to_string(),
        "cargo test --target=aarch64-apple-darwin".to_string(),
        format!("cargo test --target {host} --target aarch64-apple-darwin"),
    ] {
        let w = why(host, &cmd);
        assert!(
            w.contains("builds for") && w.contains("aarch64-apple-darwin"),
            "{cmd}: {w}"
        );
    }
    // No judged triple (the configs were not judged): any --target has no key.
    assert!(why("", &format!("cargo test --target {host}")).contains("no triple"));
}

/// A stub `df` first on PATH: 10 MiB free for the first call after `<fx>/full`
/// appears (which it removes), the real `df` otherwise.
fn stub_df(fx: &Fx) {
    let bin = fx.root.join("stub/bin");
    let df = real("df", &bin);
    exe(
        &bin.join("df"),
        &format!(
            "#!/bin/sh\nif [ -e \"$STUB_FX/full\" ]; then rm -f \"$STUB_FX/full\"; printf 'Avail\\n10240\\n'; exit 0; fi\n\
             exec '{}' \"$@\"\n",
            df.display()
        ),
    );
}

/// ⟨TLS-385⟩ The report never fills the disk: with too little free space for one line
/// (the lsp phase's), that line is not written, counted, and the lines after it and
/// the end line carry `dropped: 1`, which the run also says; the verdict, the exit code
/// and the pass records are those of a run with room. A report over 64 MiB gets no line.
///
/// Planned proofs: `pass_room` always 0 -> the lsp line is written (red); the count
/// not added (`dropped` 0) -> the end line says 0 (red).
#[test]
fn inputs_report_keeps_off_a_full_disk() {
    let fx = Fx::new();
    stub_df(&fx);
    let full = format!(": > '{}'", fx.root.join("full").display());
    let r = fx
        .gate(&[], &[("STUB_ON", "--test lsp"), ("STUB_DO", &full)])
        .ok();
    let rep = report_of(&fx, &r);
    assert!(!rep.contains_key("lsp"), "{rep:?}");
    assert_eq!(rep["program_resolve_harness"]["dropped"], 0, "{rep:?}");
    assert_eq!(rep["l4_summary_differential"]["dropped"], 1, "{rep:?}");
    assert_eq!(end_of(&fx, &r)["dropped"], 1, "{}", r.text);
    assert!(
        r.text.contains("cdo-gate: inputs report: 1 line(s) or inputs record(s) not written in this run (1 line)"),
        "{}",
        r.text
    );
    assert!(
        r.text.contains(": 6 phase(s)"),
        "records as ever: {}",
        r.text
    );
    // Over the cap: no line at all, the run as ever.
    let report = fx.pass().join("inputs-report.jsonl");
    let before = std::fs::read_to_string(&report).unwrap();
    let f = std::fs::OpenOptions::new()
        .append(true)
        .open(&report)
        .unwrap();
    f.set_len(65 * 1024 * 1024).unwrap();
    let r = fx.gate(&[], &[]).ok();
    assert!(r.text.contains(": 6 phase(s)"), "{}", r.text);
    let after = std::fs::read(&report).unwrap();
    assert_eq!(after.len(), 65 * 1024 * 1024, "nothing added");
    assert!(after.starts_with(before.as_bytes()));
    assert!(
        r.text.contains("inputs report: 8 line(s)"),
        "the start line, 6 phase lines and the end line: {}",
        r.text
    );
    // No report folder can be made (a regular file in its place): each of the 8
    // lines is counted once, never again by the end line's step.
    let fx = Fx::new();
    let file = fx.root.join("pass-is-a-file");
    write(&file, "x\n");
    let r = fx
        .gate(&[], &[("CDO_PASS_DIR", file.to_str().unwrap())])
        .ok();
    assert!(
        r.text.contains(
            "inputs report: 14 line(s) or inputs record(s) not written in this run (8 line, 6 record)"
        ),
        "each line and record once: {}",
        r.text
    );
}

/// ⟨TLS-385⟩ Report-only stays report-only (the orchestrator's condition 1): with the
/// report and the inputs records unwritable, a passing run and a failing run end with
/// the verdict, exit code and pass records of the same run with them writable, and
/// the passing run's records prove every phase to a `--skip-proven` run after it.
///
/// Planned proof: none of its own (it pins no guard: each write already ignores its
/// failure); it is the contract the guards above are judged against.
#[test]
fn an_unwritable_report_changes_no_verdict() {
    let verdict = |r: &Run| {
        r.text
            .lines()
            .filter(|l| l.starts_with("cdo-gate: PASS") || l.starts_with("cdo-gate: FAIL"))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    for fail in [None, Some("--test lsp")] {
        let env: Vec<(&str, &str)> = fail.map(|f| ("STUB_FAIL", f)).into_iter().collect();
        let fx = Fx::new();
        let good = fx.gate(&[], &env);
        let good_records = fx.records().len();
        let fx = Fx::new();
        std::fs::create_dir_all(fx.pass().join("inputs-report.jsonl")).unwrap();
        // A regular file where the folder goes: unwritable for root too.
        write(&fx.pass().join("inputs"), "not a folder\n");
        let bad = fx.gate(&[], &env);
        assert_eq!(bad.code, good.code, "{fail:?}: {}", bad.text);
        assert_eq!(verdict(&bad), verdict(&good), "{fail:?}: {}", bad.text);
        assert!(!verdict(&good).is_empty(), "precondition: {}", good.text);
        assert_eq!(fx.records().len(), good_records, "{fail:?}: {}", bad.text);
        assert!(
            bad.text.contains("could not write an inputs report line"),
            "precondition: {}",
            bad.text
        );
        if fail.is_none() {
            assert!(
                bad.text.contains("could not write the inputs record"),
                "precondition: {}",
                bad.text
            );
            // The byte records that run wrote are the ones a clean run writes: a
            // --skip-proven run on them skips every phase.
            let r = fx.skip(&[]);
            assert_eq!(r.skipped(), all(), "{}", r.text);
        }
    }
}

/// ⟨TLS-385⟩ Pass records are published and pruned under `records.lock`: with it held
/// elsewhere, a passing `--only lsp` run publishes no record and prunes none (a planted
/// stale record stays), says so, and passes as ever. Without the hold, the same run
/// publishes and prunes.
///
/// Planned proofs: the byte record's `mv` outside `pass_locked` -> it is published
/// under the hold (red); `pass_prune` outside it -> the stale record goes (red).
#[test]
fn pass_records_wait_for_the_records_lock() {
    let fx = Fx::new();
    let stale = fx.pass().join("bins/lsp/stale");
    write(&stale, "time=2000-01-01T00:00:00Z tree=x\nend\n");
    let lock = fx.pass().join("records.lock");
    // `-o`: flock alone holds it (sleep inherits no descriptor), so killing it frees it.
    // ⟨TLS-399⟩ Its own group, killed whole on drop: a kill of flock alone left the
    // sleep holding the test's output, and nextest reported the test as leaky.
    let hold = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(
            std::process::Command::new("flock")
                .arg("-o")
                .arg(&lock)
                .args(["sleep", "120"]),
        )
        .spawn()
        .unwrap(),
    );
    // Taken before the gate starts (flock creates the file once it holds it).
    let t = std::time::Instant::now();
    while !lock.exists() && t.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let r = fx.gate(&["--only", "lsp"], &[]);
    drop(hold);
    let r = r.ok();
    assert!(r.text.contains("records.lock was not taken"), "{}", r.text);
    assert_eq!(
        fx.records(),
        [(
            stale.clone(),
            "time=2000-01-01T00:00:00Z tree=x\nend\n".to_string()
        )],
        "{}",
        r.text
    );
    assert!(
        !fx.pass().join("inputs/lsp").exists()
            || std::fs::read_dir(fx.pass().join("inputs/lsp"))
                .unwrap()
                .next()
                .is_none(),
        "{}",
        r.text
    );
    let r = fx.gate(&["--only", "lsp"], &[]).ok();
    assert!(!stale.exists(), "pruned: {}", r.text);
    assert_eq!(fx.records().len(), 1, "{}", r.text);
}

/// ⟨TLS-385⟩ A memory kill is laid on the phases it happened in: the count rises in
/// the harness phase, which exits non-zero with no failed test (`oom`); the lsp phase
/// after it also exits non-zero with no failed test but saw no kill (`fail`, judged).
/// The run fails for memory as ever.
///
/// Planned proof: the old rule back (a kill anywhere in the run marks every such
/// phase; as each line is written now, a kill seen so far: `$logs/*.oom`) -> lsp
/// reads `oom` (red).
#[test]
fn a_memory_kill_marks_only_its_phase() {
    let fx = Fx::new();
    let cg = fx.root.join("cg");
    write(&cg.join("memory.events"), "oom 9\noom_kill 3\n");
    let events = cg.join("memory.events");
    let act = format!(
        "case \"$*\" in *'--test program_resolve_harness'*) printf 'oom 9\\noom_kill 5\\n' > '{}' ;; esac; \
         case \"$*\" in *'--test lsp'*|*'--test program_resolve_harness'*) exit 3 ;; esac",
        events.display()
    );
    let r = fx.gate(
        &[],
        &[
            ("CDO_GATE_CGROUP", cg.to_str().unwrap()),
            ("STUB_ON", "--test"),
            ("STUB_DO", &act),
        ],
    );
    assert_eq!(r.code, Some(1), "{}", r.text);
    assert!(
        r.text.contains("OUT OF MEMORY: 2 process(es)"),
        "{}",
        r.text
    );
    let rep = report_of(&fx, &r);
    assert_eq!(rep["lsp"]["result"], "fail", "{}", r.text);
    assert_eq!(
        rep["program_resolve_harness"]["result"], "oom",
        "{}",
        r.text
    );
    assert_eq!(
        rep["l4_summary_differential"]["result"], "pass",
        "{}",
        r.text
    );
}

/// A host suspend during the report's own memory-kill read (after a failed phase)
/// never turns that FAIL into a VOID: the read comes after the verdict.
#[test]
fn a_suspend_during_the_oom_read_keeps_a_fail() {
    let fx = Fx::new();
    let cg = fx.root.join("cg");
    let events = cg.join("memory.events");
    write(&events, "oom 9\noom_kill 3\n");
    let bin = fx.root.join("stub/bin");
    let cat = real("cat", &bin);
    // A `cat` that runs `<memory.events>.then` after each read of it.
    exe(
        &bin.join("cat"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in */cg/memory.events) '{0}' \"$1\" || exit; [ ! -e \"$1.then\" ] || sh \"$1.then\"; exit ;; esac\n\
             exec '{0}' \"$@\"\n",
            cat.display()
        ),
    );
    let sleep = fx.root.join("sleep.jsonl");
    write(&sleep, "");
    // The failing lsp call arms a one-shot suspend for the next memory-kill read.
    let then = format!(
        "rm -f \"$0\"; t=$(date -u +%Y-%m-%dT%H:%M:%SZ); \
         printf '{{\"suspended\":\"%s\",\"resumed\":\"%s\",\"seconds\":0,\"kind\":\"suspend\"}}\\n' \"$t\" \"$t\" >> '{}'",
        sleep.display()
    );
    let then_file = fx.root.join("then.sh");
    write(&then_file, &then);
    let act = format!(
        "case \"$*\" in *'--test lsp'*) cp '{}' '{}.then'; exit 3 ;; esac",
        then_file.display(),
        events.display()
    );
    let r = fx.gate(
        &[],
        &[
            ("CDO_GATE_CGROUP", cg.to_str().unwrap()),
            ("CDO_SLEEP_LOG", sleep.to_str().unwrap()),
            ("STUB_ON", "--test"),
            ("STUB_DO", &act),
        ],
    );
    assert!(
        !events.with_extension("events.then").exists(),
        "the suspend was logged: {}",
        r.text
    );
    assert!(
        std::fs::read_to_string(&sleep).unwrap().contains("suspend"),
        "precondition, a suspend line: {}",
        r.text
    );
    assert_eq!(r.code, Some(1), "a FAIL, not a VOID: {}", r.text);
    assert!(r.text.contains("[lsp] FAILED, exit 3"), "{}", r.text);
}
