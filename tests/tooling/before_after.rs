//! ⟨TLS-61⟩ `scripts/cdo-before-after`: what a change moves on CDO, base against
//! head. Every test runs in a throwaway checkout (the three scripts copied in, two
//! commits), with a stub `cargo` that "builds" stub `alsem` and `aldump` binaries
//! answering from per-side fixture files, its own speed cache
//! (`ALSEM_SPEED_CACHE`), slot folder (`CDO_SLOT_DIR`) and workspace. Nothing
//! touches the real checkout, cache, slot or CDO.

use crate::cdo_slot::Reap;
use crate::gate_scripts::{ends_within, lock_free, parked, until};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

// cdo-slot sources awake-clock (TLS-105); cdo-speed imports suspend_log (TLS-190)
// and target_heal (TLS-308).
const SCRIPTS: [&str; 7] = [
    "cdo-before-after",
    "cdo-speed",
    "cdo-slot",
    "awake-clock",
    "mem-floor",
    "suspend_log.py",
    "target_heal.py",
];

/// A stub cargo. `build`: one stub per `--bin`, with the source's `side.txt`
/// baked in (so two sides' binaries differ exactly when their `side.txt` does).
/// `test --no-run` succeeds; `test` prints `census.txt` as ENG14 census lines and
/// fails like a moved ratchet would. Every call is logged; `-V` (TLS-198: the speed
/// cache's key asks for the compilers' versions, a dry run too) in a log of its own.
const CARGO: &str = r#"#!/bin/sh
__ELF_STUB_FN__
[ "$1" = -V ] && { echo "cargo -V" >> "$BA_LOG.versions"; echo "cargo 1.96.0 (stub)"; exit 0; }
echo "cargo $* | $CARGO_TARGET_DIR | $PWD" >> "$BA_LOG"
for f in $BA_PLANT; do case "$f" in "$CARGO_TARGET_DIR"/*) [ -e "$f" ] && echo "PLANTED $f" >> "$BA_LOG" ;; esac; done
for f in "$CARGO_TARGET_DIR"/.before-after*.lock; do
  [ -e "$f" ] || continue
  if flock -n "$f" true; then echo "lock $(basename "$f") free"; else echo "lock $(basename "$f") held"; fi >> "$BA_LOG"
done
[ -n "$BA_CARGO_FAIL" ] && exit 1
side=$(cat side.txt)
echo "$1 $side $TREE_SITTER_AL_PATH" >> "$BA_LOG.grammar"
case "$1" in
build)
  mkdir -p "$CARGO_TARGET_DIR/release-fast"
  prev=""
  for a in "$@"; do
    if [ "$prev" = --bin ]; then
      printf 'BA_SELF="$0" exec "%s" %s %s "$@"\n' "$BA_STUB" "$a" "$side" | elf_stub_to "$CARGO_TARGET_DIR/release-fast/$a"
    fi
    prev=$a
  done ;;
test)
  case " $* " in *" --no-run "*) ;; *) echo "cargo test at measure time" >&2; exit 1 ;; esac
  exe="${CARGO_TARGET_DIR:-$PWD/target}/cdo/deps/al_sem-test"
  mkdir -p "$(dirname "$exe")"
  {
    printf '#!/bin/sh\necho "census-bin $0 $*" >> "$BA_LOG"\nF="$BA_FIX/%s"\n' "$side"
    printf '[ -f "$F/no-census" ] && exit 101\n'
    sed "s/^/echo 'ENG14-CENSUS /; s/\$/'/" census.txt
    printf '[ -f "$F/census-panic" ] && { echo "panicked: something else" >&2; exit 101; }\n'
    printf 'echo "untrusted routines per app moved: explain the change, then re-pin" >&2\nexit 101\n'
  } | if [ -f "$BA_FIX/$side/census-script" ]; then cat > "$exe"; chmod +x "$exe"; else elf_stub_to "$exe"; fi
  echo '{"reason":"compiler-artifact","target":{"kind":["bin"]},"profile":{"test":true},"executable":"/nonexistent"}'
  printf '{"reason":"compiler-artifact","target":{"kind":["lib"]},"profile":{"test":true},"executable":"%s"}\n' "$exe"
  echo '{"reason":"build-finished","success":true}' ;;
esac
"#;

/// The stub behind every built binary: `<tool> <side> <args>`, answering from
/// `$BA_FIX/<side>/`. `fail-<tool>-<first arg>` there makes that command exit 3;
/// `dirty-ws` makes `aldump` leave a file in the workspace (the input moving);
/// ⟨TLS-387⟩ `edit-pkg` makes it append to the workspace's `.alpackages/x.app`,
/// `restore-ws` check `a.txt` out again, `touch-pkg` touch `.alpackages/x.app` (a write
/// that leaves its bytes), `add-config` write `~/.al-sem/config.json`, `transient-pkg` make
/// and remove the workspace's parent's `.alpackages`, `edit-self` append to the running
/// binary (`BA_SELF`, its path);
/// `sleep-line` makes it append a suspend line of that second to the fake host
/// suspend log (`CDO_SLEEP_LOG`, TLS-190); `sleep-line-old` one that ended 10
/// minutes before (900..600 s ago: far outside every window of the run, so load
/// cannot bring it within PAD).
const STUB: &str = r#"#!/bin/sh
tool=$1 side=$2
shift 2
echo "$tool $side $*" >> "$BA_LOG"
F="$BA_FIX/$side"
[ -f "$F/fail-$tool-$1" ] && { echo "stub failure" >&2; exit 3; }
case "$tool $1" in
"alsem --version") echo "alsem stub $side" ;;
"alsem fingerprint") echo "slot: $(bash "$BA_SLOT" status 2>&1)" >> "$BA_LOG"; while [ $# -gt 0 ]; do [ "$1" = --out ] && cp "$F/fingerprint.json" "$2"; shift; done ;;
"alsem analyze") case " $* " in *" --scope all "*) cat "$F/analyze-all.json" ;; *) cat "$F/analyze-primary.json" ;; esac ;;
"aldump --program-call-graph-stats") cat "$F/stats.json"; [ -f "$F/dirty-ws" ] && touch "$2/moved.txt"; [ -f "$F/edit-ws" ] && echo again >> "$2/a.txt"
  [ -f "$F/edit-pkg" ] && echo again >> "$2/.alpackages/x.app"; [ -f "$F/restore-ws" ] && git -C "$2" checkout -q -- a.txt
  [ -f "$F/touch-pkg" ] && touch "$2/.alpackages/x.app"
  [ -f "$F/add-config" ] && mkdir -p "$HOME/.al-sem" && echo '{}' > "$HOME/.al-sem/config.json"
  [ -f "$F/transient-pkg" ] && mkdir "$2/../.alpackages" && rmdir "$2/../.alpackages"
  [ -f "$F/edit-self" ] && echo '#' >> "$BA_SELF"
  if [ -f "$F/sleep-line" ]; then t=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    printf '{"suspended":"%s","resumed":"%s","seconds":0,"kind":"suspend"}\n' "$t" "$t" >> "$CDO_SLEEP_LOG"; fi
  if [ -f "$F/sleep-line-old" ]; then now=$(date +%s)
    a=$(date -u -d "@$((now - 900))" +%Y-%m-%dT%H:%M:%SZ); b=$(date -u -d "@$((now - 600))" +%Y-%m-%dT%H:%M:%SZ)
    printf '{"suspended":"%s","resumed":"%s","seconds":300,"kind":"suspend"}\n' "$a" "$b" >> "$CDO_SLEEP_LOG"; fi ;;
esac
exit 0
"#;

fn findings(rows: &[(&str, &str)]) -> Value {
    let rows: Vec<Value> = rows
        .iter()
        .map(|(d, f)| json!({"detector": d, "fingerprint": f}))
        .collect();
    json!({"payload": {"findings": rows}})
}

struct Ba {
    dir: tempfile::TempDir,
    c1: String,
    c2: String,
}

/// ⟨TLS-198⟩ The speed cache's grammar snapshots are read-only: give write access
/// back, or the temporary folder could not be removed.
impl Drop for Ba {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(self.dir.path())
            .status();
    }
}

impl Ba {
    /// Commit c1 has side A (census "app X: 9"), c2 side B ("app X: 8").
    fn new() -> Ba {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = |r: &str| dir.path().join(r);
        for r in ["repo/scripts", "grammar", "ws", "bin", "fix"] {
            std::fs::create_dir_all(p(r)).unwrap();
        }
        // ⟨TLS-349⟩ With cdo-slot, its whole compared set.
        let set = crate::cdo_slot::slot_files();
        for s in SCRIPTS.into_iter().chain(set.iter().map(String::as_str)) {
            let to = p(&format!("repo/scripts/{s}"));
            std::fs::copy(format!("{}/scripts/{s}", env!("CARGO_MANIFEST_DIR")), &to).unwrap();
        }
        // ⟨TLS-308⟩ Its binaries are ELF stubs (cdo-speed keeps only ELF files).
        std::fs::write(
            p("bin/cargo"),
            CARGO.replace("__ELF_STUB_FN__", &crate::elf_stub::shell_fn()),
        )
        .unwrap();
        std::fs::write(p("stub"), STUB).unwrap();
        // ⟨TLS-198⟩ The key's other compilers and rustup: fixed stubs, never the
        // host's.
        for (tool, out) in [
            ("rustc", "rustc 1.96.0 (stub)"),
            ("cc", "cc (stub) 14"),
            ("rustup", "no overrides"),
        ] {
            std::fs::write(
                p(&format!("bin/{tool}")),
                format!("#!/bin/sh\necho '{out}'\n"),
            )
            .unwrap();
        }
        for f in ["bin/cargo", "stub", "bin/rustc", "bin/cc", "bin/rustup"] {
            std::fs::set_permissions(p(f), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let side = |s: &str, primary: &[(&str, &str)], fp: &[&str], unknown: u32| {
            let d = p(&format!("fix/{s}"));
            std::fs::create_dir_all(&d).unwrap();
            let mut all = primary.to_vec();
            all.push(("d4", "f9"));
            let write = |n: &str, v: Value| std::fs::write(d.join(n), v.to_string()).unwrap();
            write("analyze-primary.json", findings(primary));
            write("analyze-all.json", findings(&all));
            write("fingerprint.json", json!({ "ids": fp }));
            write(
                "stats.json",
                json!({
                    "wholeProgram": {"total": 10, "unknown": unknown,
                        "realUnknownRate": f64::from(unknown) / 10.0,
                        "unknownByReason": {"r1": unknown}},
                    "primaryScoped": {"total": 4, "unknown": 1, "realUnknownRate": 0.25},
                }),
            );
        };
        side(
            "A",
            &[("d1", "f1"), ("d1", "f2"), ("d2", "f3")],
            &["X:Interface:Foo", "X:Interface:Gone"],
            5,
        );
        for s in ["B", "C"] {
            side(
                s,
                &[("d1", "f1"), ("d3", "f4")],
                &["X:Interface:Foo", "X:Interface:New"],
                3,
            );
        }
        let mut ba = Ba {
            dir,
            c1: String::new(),
            c2: String::new(),
        };
        std::fs::write(ba.path("ws/a.txt"), "one\n").unwrap();
        ba.commit("ws");
        // ⟨TLS-357⟩ Every revision names its grammar: g1, a commit of the clone.
        ba.git("grammar", &["init", "-q"]);
        let g1 = crate::grammar_commit(&ba.path("grammar"), "g1", "g1");
        crate::stamp_grammar(&ba.path("repo"), &g1[..8], "g1");
        ba.c1 = ba.commit_side("A", "untrusted in app X: 9");
        ba.c2 = ba.commit_side("B", "untrusted in app X: 8");
        ba
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn git(&self, repo: &str, args: &[&str]) -> String {
        let out = crate::git::run(&self.path(repo), args);
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, repo: &str) -> String {
        if !self.path(repo).join(".git").exists() {
            self.git(repo, &["init", "-q"]);
        }
        self.git(repo, &["add", "-A"]);
        self.git(repo, &["commit", "-q", "-m", "c"]);
        self.git(repo, &["rev-parse", "HEAD"])
    }

    /// A repo commit whose sources build side `side` with census line `census`.
    fn commit_side(&self, side: &str, census: &str) -> String {
        std::fs::write(self.path("repo/side.txt"), format!("{side}\n")).unwrap();
        std::fs::write(self.path("repo/census.txt"), format!("{census}\n")).unwrap();
        self.commit("repo")
    }

    /// ⟨TLS-198⟩ A commit's folder in the speed cache, relative to the throwaway:
    /// the one `cache/bin/<commit>-g<grammar commit>-r<compilers>` (`run` gives an
    /// empty `CARGO_HOME` and stub compilers; `gate_scripts` pins the digest).
    fn bin(&self, commit: &str) -> String {
        // ⟨TLS-357⟩ The grammar the commit names (its stamp), resolved in the clone.
        let stamp = self.git(
            "repo",
            &["show", &format!("{commit}:src/engine/gate/cache_prune.rs")],
        );
        let named = stamp
            .split("-test-")
            .nth(1)
            .unwrap()
            .split("-native")
            .next()
            .unwrap();
        let g = self.git("grammar", &["rev-parse", &format!("{named}^{{commit}}")]);
        let prefix = format!("{commit}-g{}-r", &g[..12]);
        let found: Vec<String> = std::fs::read_dir(self.path("cache/bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(&prefix))
            .collect();
        assert_eq!(found.len(), 1, "one {prefix}* folder, found {found:?}");
        format!("cache/bin/{}", found[0])
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.path("calls.log")).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = std::fs::remove_file(self.path("calls.log"));
        let _ = std::fs::remove_file(self.path("calls.log.versions"));
        let _ = std::fs::remove_file(self.path("calls.log.grammar"));
    }

    /// ⟨TLS-327⟩ `scripts/cdo-slot <sub>` runs `sh` from now on; every other call is real.
    fn fake_slot(&self, sub: &str, sh: &str) {
        let slot = self.path("repo/scripts/cdo-slot");
        let real = self.path("repo/scripts/cdo-slot.real");
        // A second stand-in replaces the first, or the first would run itself for ever.
        if !real.exists() {
            std::fs::rename(&slot, &real).unwrap();
        }
        let wrapper = format!(
            "[ \"$1\" = {sub} ] && {{ {sh}; }}\n\
             exec bash \"$(dirname \"$0\")/cdo-slot.real\" \"$@\"\n"
        );
        std::fs::write(&slot, wrapper).unwrap();
    }

    /// ⟨TLS-327⟩ The release-fast profile folder the speed cache builds in (one compiler
    /// here, so one folder; a build made it), with its binaries forgotten.
    fn forget_cached(&self) -> PathBuf {
        std::fs::remove_dir_all(self.path("cache/bin")).unwrap();
        // ⟨TLS-379⟩ A base also takes a build kept by its build inputs.
        let _ = std::fs::remove_dir_all(self.path("cache/inputs"));
        let target = std::fs::read_dir(self.path("cache/build"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                let name = p.file_name().unwrap().to_string_lossy();
                name.starts_with("target")
            })
            .expect("the cache's target folder");
        target.join("release-fast")
    }

    /// `cdo-before-after --ws <ws> <args>` in the throwaway: (exit, output).
    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> (Option<i32>, String) {
        self.run_in("repo", args, extra)
    }

    /// The same, started in `dir`.
    fn run_in(&self, dir: &str, args: &[&str], extra: &[(&str, &str)]) -> (Option<i32>, String) {
        // ⟨TLS-322⟩ On x86-64: its timed slot is refused elsewhere.
        self.run_on("x86_64", dir, args, extra)
    }

    /// The same on a host whose `uname -m` says `machine`.
    fn run_on(
        &self,
        machine: &str,
        dir: &str,
        args: &[&str],
        extra: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let out = self
            .cmd(machine, dir, args, extra)
            .output()
            .expect("spawn python3 cdo-before-after");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }

    /// `run_on`'s command, not started.
    fn cmd(
        &self,
        machine: &str,
        dir: &str,
        args: &[&str],
        extra: &[(&str, &str)],
    ) -> std::process::Command {
        // ⟨TLS-178⟩ Through clean_env (it cleared the environment itself
        // before): the keeper hook then comes from the one place that sets
        // it, and `owned` marks it for the sentinel.
        let mut cmd = crate::clean_env::command("python3");
        crate::cdo_slot::owned(&mut cmd)
            .arg(self.path("repo/scripts/cdo-before-after"))
            .arg("--ws")
            .arg(self.path("ws"))
            .args(args)
            .current_dir(self.path(dir))
            .env("HOME", self.path("home"))
            // ⟨TLS-198⟩ No user Cargo config: the cache key has no `-c` part.
            .env("CARGO_HOME", self.path("home/.cargo"))
            .env("ALSEM_SPEED_CACHE", self.path("cache"))
            .env("CARGO_TARGET_DIR", self.path("target"))
            .env("TREE_SITTER_AL_PATH", self.path("grammar"))
            .env("CDO_SLOT_DIR", self.path("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_SLOT_POLL_S", "1")
            // TLS-89: its hold is timed; no real build of this machine may hold it up.
            .env("CDO_SLOT_BUILD_NAMES", "tls89-none")
            .env("CDO_SLOT_BUILD_SCRIPTS", "tls89-none")
            .env("BA_LOG", self.path("calls.log"))
            .env("BA_FIX", self.path("fix"))
            .env("BA_STUB", self.path("stub"))
            .env("BA_SLOT", self.path("repo/scripts/cdo-slot"))
            // TLS-190: never the host's real suspend log; none here unless a
            // test's stub writes one (`sleep-line`).
            .env("CDO_SLEEP_LOG", self.path("sleep.jsonl"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.path("bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            );
        for (k, v) in extra {
            cmd.env(k, v);
        }
        crate::on_host(&mut cmd, machine);
        cmd
    }

    /// ⟨TLS-327⟩ A run in the repo, started, its output in `run.log`. A timing's drain
    /// needs no quiet stretch here (`CDO_SLOT_TIMED_GRACE_S`).
    fn spawn(&self, args: &[&str], extra: &[(&str, &str)]) -> Reap {
        let f = std::fs::File::create(self.path("run.log")).unwrap();
        let mut cmd = self.cmd("x86_64", "repo", args, extra);
        cmd.env("CDO_SLOT_TIMED_GRACE_S", "0")
            .stdout(f.try_clone().unwrap())
            .stderr(f);
        Reap(cmd.spawn().unwrap())
    }

    /// `cdo-slot <args>` as session `session` in the same slot, its output in `slot.log`.
    fn slot(&self, session: &str, args: &[&str], extra: &[(&str, &str)]) -> Reap {
        let f = std::fs::File::create(self.path("slot.log")).unwrap();
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(self.path("repo/scripts/cdo-slot"))
            .args(args)
            .env("CDO_SLOT_DIR", self.path("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_SLOT_POLL_S", "1")
            .env("CDO_SLOT_TIMED_GRACE_S", "0")
            .env("CDO_SLOT_TIMED_WAIT_S", "60")
            .env("CLAUDE_CODE_SESSION_ID", session)
            .envs(extra.iter().copied())
            .stdout(f.try_clone().unwrap())
            .stderr(f);
        crate::on_host(&mut cmd, "x86_64");
        Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    }

    fn sleeper(&self) -> Reap {
        let mut cmd = crate::clean_env::command("sleep");
        cmd.arg("600");
        Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap())
    }

    /// Another owner's timing, live once this returns; drop the result to end it.
    fn timing(&self) -> Reap {
        let sleeper = self.sleeper();
        let pid = sleeper.id().to_string();
        let args = [
            "acquire", "lane", "a timing", "--wait", "--bind", &pid, "--timed",
        ];
        let mut acq = self.slot("timer", &args, &[]);
        let code = ends_within(&mut acq, 90, "the timing waited for the run");
        assert_eq!(code, Some(0), "{}", self.read("slot.log"));
        sleeper
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap_or_default()
    }

    /// `lock` held by another process until the result is dropped.
    fn hold_lock(&self, lock: &Path) -> Reap {
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let mut cmd = crate::clean_env::command("flock");
        cmd.arg("-o").arg(lock).args(["sleep", "600"]);
        let h = Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
        until(10, "the holder never took the lock", || !lock_free(lock));
        h
    }

    fn report(&self, out: &str) -> Value {
        let text = std::fs::read_to_string(self.path(out).join("report.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn out(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_string()
    }
}

fn exists(p: &Path) -> bool {
    p.exists()
}

/// Two commits, every measurement, `--census` and a `--pattern`: the report
/// names exactly what moved, the cache keeps both binaries per commit, a second
/// run builds nothing, and `--dry-run` runs nothing and says what is cached.
///
/// Mutations (2026-11-15), each red here, green reverted: `cached_binary`
/// copying only its first missing binary (`missing[:1]`) -> the first run exits
/// 1 (no aldump); its `missing` list ignoring `extra` (`("alsem",)`) -> the
/// first run exits 1 (aldump never built); it building every binary, not only
/// the missing ones -> the aldump-only build check fails; every detector taken
/// as moved (`if True`) -> `moved` holds d4; `flatten` skipping nested numbers
/// -> `unknownByReason.r1` missing; the census sides swapped -> added and
/// removed swapped; r4 (review r2, sol): the census run with `cargo test` at
/// measure time again -> the stub refuses it, no census line, exit 1 (here, in
/// the working-tree test and in the census refusals).
#[test]
fn before_after_reports_what_moved_and_caches_both_binaries() {
    let t = Ba::new();
    let out = t.out("out1");
    let (code, text) = t.run(
        &[
            "--census",
            "--pattern",
            ":Interface:[A-Za-z]*",
            "--out",
            &out,
            &t.c1,
            &t.c2,
        ],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let rep = t.report("out1");
    assert_eq!(rep["void"], Value::Null);
    let primary = &rep["findings"]["analyze-primary"];
    assert_eq!(primary["total"], json!([3, 2]));
    assert_eq!(
        primary["moved"],
        json!({"d1": [2, 1], "d2": [1, 0], "d3": [0, 1]})
    );
    assert_eq!(
        primary["fingerprints"],
        json!({"added": ["f4"], "removed": ["f2", "f3"], "kept": 1})
    );
    assert_eq!(
        rep["findings"]["analyze-all"]["moved"],
        json!({"d1": [2, 1], "d2": [1, 0], "d3": [0, 1]})
    );
    assert_eq!(rep["findings"]["analyze-all"]["fingerprints"]["kept"], 2);
    let whole = &rep["histogram"]["wholeProgram"];
    assert_eq!(whole["unknown"], json!([5, 3]));
    assert_eq!(whole["realUnknownRate"], json!([0.5, 0.3]));
    assert_eq!(
        whole["moved"],
        json!({"realUnknownRate": [0.5, 0.3], "unknown": [5, 3], "unknownByReason.r1": [5, 3]})
    );
    assert_eq!(rep["histogram"]["primaryScoped"]["moved"], json!({}));
    assert_eq!(
        rep["patterns"][":Interface:[A-Za-z]*"],
        json!({"occurrences": [2, 2], "distinct": [2, 2],
               "added": [":Interface:New"], "removed": [":Interface:Gone"]})
    );
    assert_eq!(
        rep["census"],
        json!({"added": ["ENG14-CENSUS untrusted in app X: 8"],
               "removed": ["ENG14-CENSUS untrusted in app X: 9"]})
    );
    let md = std::fs::read_to_string(t.path("out1/report.md")).unwrap();
    for line in [
        "- d2: 1 -> 0",
        "unknown 5 -> 3, realUnknownRate 0.5 -> 0.3",
        "- + ENG14-CENSUS untrusted in app X: 8",
    ] {
        assert!(md.contains(line), "{line} not in:\n{md}");
    }
    // Base measured before head, each command once per side.
    let log = t.log();
    let calls: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("alsem ") || l.starts_with("aldump "))
        .filter(|l| !l.contains("--version"))
        .map(|l| &l[..l.find(' ').unwrap() + 2])
        .collect();
    assert_eq!(
        calls,
        [
            "alsem A", "alsem A", "alsem A", "aldump A", "alsem B", "alsem B", "alsem B",
            "aldump B"
        ],
        "{log}"
    );
    // The census ran from each side's copied test executable (review r2, sol).
    for side in ["base", "head"] {
        let bin = format!(
            "census-bin {}",
            t.path(&format!("out1/census-bin/{side}")).display()
        );
        assert!(log.contains(&bin), "{bin} not in {log}");
    }
    // Each side measured while this run held the slot.
    let slot: Vec<&str> = log.lines().filter(|l| l.starts_with("slot: ")).collect();
    assert_eq!(slot.len(), 2, "{log}");
    assert!(
        slot.iter()
            .all(|l| l.starts_with("slot: held by before-after")),
        "{log}"
    );
    // TLS-89: and the hold was timed (no build may run beside a measurement).
    // Mutation (2026-11-18): `--timed` dropped from `take_slot` -> no `timed by` line (red).
    assert_eq!(
        log.lines()
            .filter(|l| l.starts_with("timed by before-after since"))
            .count(),
        2,
        "{log}"
    );
    // One cache: both binaries kept per commit, beside cdo-speed's alsem.
    for c in [&t.c1, &t.c2] {
        for b in ["alsem", "aldump"] {
            assert!(exists(&t.path(&format!("{}/{b}", t.bin(c)))), "{b} of {c}");
        }
    }

    // A second run builds no binary; with only cdo-speed's alsem cached for a
    // commit, only its aldump is built.
    std::fs::remove_file(t.path(&format!("{}/aldump", t.bin(&t.c1)))).unwrap();
    // ⟨TLS-387⟩ The base would take it from the build-inputs cache instead.
    std::fs::remove_dir_all(t.path("cache/inputs")).unwrap();
    t.clear_log();
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    let builds: Vec<String> = t
        .log()
        .lines()
        .filter(|l| l.starts_with("cargo build"))
        .map(|l| l.split(" | ").next().unwrap().to_string())
        .collect();
    assert_eq!(
        builds,
        ["cargo build --profile release-fast --bin aldump"],
        "{}",
        t.log()
    );
    t.clear_log();
    let out2 = t.out("out2");
    let (code, text) = t.run(&["--out", &out2, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!t.log().contains("cargo build"), "{}", t.log());
    assert!(
        !t.log().contains("cargo test"),
        "census is off by default: {}",
        t.log()
    );

    // --dry-run: no build, no measurement, the cache named.
    t.clear_log();
    let (code, text) = t.run(&["--dry-run", &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(t.log(), "", "dry run ran something");
    assert!(text.contains("cached in"), "{text}");
}

/// The head side defaults to `.`, the working tree with its edits, built in
/// `<target>/before-after-head` (never the cache, never the main target).
///
/// Mutations (2026-11-15): `build_side`'s `.` branch with no `CARGO_TARGET_DIR`
/// of its own (`env = dict(os.environ)`) -> it builds into the main target and
/// the run exits 1 (no binary in `before-after-head`); r2 (review r1, sol): it
/// returning the shared target instead of its copy (`return built`) -> the
/// head's binary path is not `out/head-bin/alsem`; r4 (review r3, sol): `out`
/// not made absolute -> the relative `--out`'s census executable is not found
/// (exit 1); the census build's lock not taken -> the stub reports
/// `.before-after-census.lock` free; the head build's lock not taken -> it
/// reports `.before-after.lock` free.
#[test]
fn before_after_head_defaults_to_the_working_tree() {
    let t = Ba::new();
    std::fs::write(t.path("repo/side.txt"), "C\n").unwrap();
    std::fs::write(t.path("repo/census.txt"), "untrusted in app X: 7\n").unwrap();
    // ⟨TLS-308⟩ Use pins: an empty rlib planted in the head build's profile and in
    // the census build's is reset before each cargo call (the stub logs `PLANTED`
    // otherwise). Proofs (Edit, reverted; proofs.md): `build_side`'s `heal` call
    // removed -> red; `build_census`'s removed -> red.
    let plant: Vec<String> = ["target/before-after-head/release-fast", "target/cdo"]
        .iter()
        .map(|p| {
            let f = t.path(&format!("{p}/deps/libz-planted.rlib"));
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"").unwrap();
            f.display().to_string()
        })
        .collect();
    let plant = plant.join(" ");
    // A relative --out (the run's folder is the repo).
    let (code, text) = t.run(
        &["--census", "--out", "out", &t.c2],
        &[("BA_PLANT", plant.as_str())],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(!t.log().contains("PLANTED"), "{}", t.log());
    for f in plant.split(' ') {
        assert!(!std::path::Path::new(f).exists(), "{f} left: {text}");
    }
    std::fs::rename(t.path("repo/out"), t.path("out")).unwrap();
    assert_eq!(
        t.report("out")["census"]["added"],
        json!(["ENG14-CENSUS untrusted in app X: 7"])
    );
    // Both working-tree builds ran holding their target's lock (review r3, sol).
    let log = t.log();
    for lock in [".before-after.lock", ".before-after-census.lock"] {
        assert!(log.contains(&format!("lock {lock} held")), "{lock}: {log}");
    }
    assert!(!log.contains(" free"), "{log}");
    let head_target = format!("| {} |", t.path("target/before-after-head").display());
    assert!(
        t.log()
            .lines()
            .any(|l| l.starts_with("cargo build") && l.contains(&head_target)),
        "{}",
        t.log()
    );
    assert!(t.log().contains("alsem C fingerprint"), "{}", t.log());
    let rep = t.report("out");
    // Measured from this run's own copy, not the shared target (review r1, sol).
    assert_eq!(
        rep["head"]["alsem"],
        json!(t.path("repo/out/head-bin/alsem").to_str().unwrap()),
    );
    assert_eq!(rep["findings"]["analyze-primary"]["moved"], json!({}));
}

/// ⟨TLS-357⟩ Each side builds against the grammar its own revision names: the base (c1,
/// grammar g1) and a head naming g2, their binaries and their census builds alike, and
/// the working tree against the grammar its own stamp names, never the clone's HEAD.
#[test]
fn before_after_builds_each_side_against_its_own_grammar() {
    let t = Ba::new();
    let g1 = t.git("grammar", &["rev-parse", "HEAD"]);
    let g2 = crate::grammar_commit(&t.path("grammar"), "g2", "g2");
    crate::stamp_grammar(&t.path("repo"), &g2[..8], "g2");
    let c3 = t.commit_side("B", "untrusted in app X: 8");
    let snap = |g: &str| t.path(&format!("cache/grammar/{g}")).display().to_string();
    // The clone's HEAD (g2) is neither side's grammar for the base.
    let (code, text) = t.run(&["--census", "--out", &t.out("o1"), &t.c1, &c3], &[]);
    assert_eq!(code, Some(0), "{text}");
    let mut seen: Vec<String> = t
        .read("calls.log.grammar")
        .lines()
        .map(String::from)
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(
        seen,
        [
            format!("build A {}", snap(&g1)),
            format!("build B {}", snap(&g2)),
            format!("test A {}", snap(&g1)),
            format!("test B {}", snap(&g2)),
        ],
        "{text}"
    );
    for (c, g) in [(&t.c1, &g1), (&c3, &g2)] {
        assert!(t.bin(c).contains(&format!("-g{}-r", &g[..12])), "{c}");
    }
    // The working tree, stamped back to g1, against g1 (the clone's HEAD is g2).
    t.clear_log();
    crate::stamp_grammar(&t.path("repo"), &g1[..8], "g1");
    std::fs::write(t.path("repo/side.txt"), "C\n").unwrap();
    let (code, text) = t.run(&["--census", "--out", &t.out("o2"), &c3], &[]);
    assert_eq!(code, Some(0), "{text}");
    let seen = t.read("calls.log.grammar");
    for l in [
        format!("build C {}", snap(&g1)),
        format!("test C {}", snap(&g1)),
    ] {
        assert!(seen.lines().any(|s| s == l), "{l} not in {seen}");
    }
    assert!(
        !seen
            .lines()
            .any(|s| s.contains(" C ") && s.contains(&snap(&g2))),
        "{seen}"
    );
}

/// The default output folder under a relative `CARGO_TARGET_DIR` (the run's
/// folder is the repo) still works with `--census`, whose base side runs from
/// its archived sources.
///
/// Mutation (2026-11-15, review r4, sol): the default `out` not made absolute
/// (`abspath` only around `a.out`) -> the base census executable is not found,
/// exit 1.
#[test]
fn before_after_default_out_under_a_relative_target() {
    let t = Ba::new();
    let (code, text) = t.run(
        &["--census", &t.c1, &t.c2],
        &[("CARGO_TARGET_DIR", "rel-target")],
    );
    assert_eq!(code, Some(0), "{text}");
    let runs: Vec<_> = std::fs::read_dir(t.path("repo/rel-target/before-after"))
        .unwrap()
        .collect();
    assert_eq!(runs.len(), 1);
    let run = runs[0].as_ref().unwrap().path();
    assert!(run.join("report.md").exists(), "{}", run.display());
}

/// ⟨TLS-316⟩ Started outside the checkout, the working tree's census builds under the
/// repo's relative `CARGO_TARGET_DIR` (where cargo runs), like its binaries; and with
/// the variable unset and no answer from cargo, the run refuses (exit 2) and builds
/// nothing.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls316/proofs.md.
#[test]
fn before_after_resolves_cargos_target() {
    let t = Ba::new();
    std::fs::write(t.path("repo/side.txt"), "A\n").unwrap();
    let (code, text) = t.run_in(
        "",
        &["--census", &t.c2],
        &[("CARGO_TARGET_DIR", "rel-target")],
    );
    assert_eq!(code, Some(0), "{text}");
    let census = format!(
        "| {} | {}",
        t.path("repo/rel-target").display(),
        t.path("repo").display()
    );
    assert!(
        t.log()
            .lines()
            .any(|l| l.starts_with("cargo test ") && l.ends_with(&census)),
        "{}",
        t.log()
    );
    assert!(!t.path("rel-target").exists(), "{text}");

    t.clear_log();
    // Empty reads as unset; the stub answers `metadata` with nothing.
    let (code, text) = t.run(&[&t.c1, &t.c2], &[("CARGO_TARGET_DIR", "")]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("REFUSED: cargo's target dir cannot be resolved"),
        "{text}"
    );
    assert!(!t.log().contains("cargo build"), "{}", t.log());
}

/// Every refusal exits non-zero and says why: the same tree (2); binaries that
/// came out identical (1, nothing measured); a command that fails on base (head
/// never measured); a census with no census line, or one that panicked for
/// another reason than its ratchet; a histogram missing a section; a workspace
/// that moved during the base or the head side (VOID, 1, the report written);
/// the working tree's build failing (and a reused --out's old report removed).
///
/// Mutations (2026-11-15), each failing its own case: the same-tree check off
/// -> that run exits 1 (identical binaries) instead of 2; the binary sha256
/// check off -> the identical-binaries run measures and exits 0; `measure`'s
/// `if rc != 0` off -> the failed command is not named (the run dies later on
/// the empty output); the census `if not lines` off -> exits 0; r2 (review r1,
/// Fable): the census `not whole` off -> the panicked census exits 0; the
/// missing-`unknown` check off -> exits 0; the after-side workspace reads left
/// out of `reads` -> the head-side move exits 0; the working tree's `if rc !=
/// 0` off -> not named (dies on the missing binary); the old-report removal off
/// -> the VOID report.json is still there; r3 (review r1, sol): the edits hash
/// left out of `reads` -> the same-count edit exits 0; the `--version` exit
/// check off -> the failed `--version` is not named; r4 (review r2, sol): the
/// --out lock not taken -> the held --out runs and exits 0.
#[test]
fn before_after_refuses_what_it_cannot_compare() {
    let t = Ba::new();
    let out = t.out("out");

    let (code, text) = t.run(&["--out", &out, &t.c2, &t.c2], &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("have the same source tree"), "{text}");
    let (code, text) = t.run(&["--dry-run", &t.c2, &t.c2], &[]);
    assert_eq!(code, Some(2), "{text}");

    // c3: other sources, the same binaries (side B again).
    std::fs::write(t.path("repo/other.txt"), "x\n").unwrap();
    let c3 = t.commit("repo");
    t.clear_log();
    let (code, text) = t.run(&["--out", &out, &t.c2, &c3], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("the two alsem binaries are the same"),
        "{text}"
    );
    assert!(!t.log().contains("alsem B fingerprint"), "{}", t.log());

    std::fs::write(t.path("fix/A/fail-alsem-analyze"), "").unwrap();
    t.clear_log();
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("base: analyze-primary exited 3") && text.contains("stub failure"),
        "{text}"
    );
    assert!(!t.log().contains("alsem B"), "head measured: {}", t.log());
    std::fs::remove_file(t.path("fix/A/fail-alsem-analyze")).unwrap();

    std::fs::write(t.path("fix/A/no-census"), "").unwrap();
    let (code, text) = t.run(&["--census", "--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("base: the census printed no ENG14-CENSUS line"),
        "{text}"
    );
    std::fs::remove_file(t.path("fix/A/no-census")).unwrap();
    // A census that panics for another reason than its ratchet is partial.
    std::fs::write(t.path("fix/B/census-panic"), "").unwrap();
    let (code, text) = t.run(&["--census", "--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("head: the census did not finish"), "{text}");
    std::fs::remove_file(t.path("fix/B/census-panic")).unwrap();
    // ⟨TLS-308 fix check⟩ A census test binary that is no ELF file (a script) is
    // never copied or run. Proof (proofs.md F5): `elf=True` off -> it runs.
    std::fs::write(t.path("fix/A/census-script"), "").unwrap();
    let (code, text) = t.run(&["--census", "--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is not an ELF file"), "{text}");
    std::fs::remove_file(t.path("fix/A/census-script")).unwrap();

    // A histogram with a section missing is no comparison.
    let stats = t.path("fix/B/stats.json");
    let kept = std::fs::read_to_string(&stats).unwrap();
    std::fs::write(&stats, r#"{"wholeProgram": {"unknown": 3}}"#).unwrap();
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("head: the call-graph stats have no primaryScoped.unknown"),
        "{text}"
    );
    std::fs::write(&stats, kept).unwrap();

    // The workspace moves during the base side, then during the head side (its
    // last command): both void the report.
    for side in ["A", "B"] {
        std::fs::write(t.path(&format!("fix/{side}/dirty-ws")), "").unwrap();
        let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
        assert_eq!(code, Some(1), "side {side}: {text}");
        assert!(text.contains("VOID: the workspace moved"), "{text}");
        assert!(t.report("out")["void"].is_string());
        std::fs::remove_file(t.path(&format!("fix/{side}/dirty-ws"))).unwrap();
        std::fs::remove_file(t.path("ws/moved.txt")).unwrap();
    }

    // A file already dirty changes again: the dirty count stays, the edits hash
    // does not (review r1, sol).
    std::fs::write(t.path("ws/a.txt"), "dirty\n").unwrap();
    std::fs::write(t.path("fix/A/edit-ws"), "").unwrap();
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("VOID: the workspace moved"), "{text}");
    std::fs::remove_file(t.path("fix/A/edit-ws")).unwrap();
    t.git("ws", &["checkout", "--", "a.txt"]);

    // Another run holding the same --out (review r2, sol).
    std::fs::create_dir_all(t.path("out")).unwrap();
    // `-o`: only flock holds the lock (not its sleep), so killing it frees the lock.
    // TLS-178: in a Reap, so its drop ends the whole group, flock's `sleep` too
    // (a kill of flock alone left the sleep holding the test's output: nextest
    // reported the test as leaky).
    let holder = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(
            std::process::Command::new("flock")
                .arg("-o")
                .arg(t.path("out/.before-after-out.lock"))
                .args(["sleep", "60"]),
        )
        .spawn()
        .unwrap(),
    );
    let start = std::time::Instant::now();
    let mut code_text = (None, String::new());
    while start.elapsed() < std::time::Duration::from_secs(10) {
        code_text = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
        if code_text
            .1
            .contains("another cdo-before-after run is using")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    drop(holder);
    let (code, text) = code_text;
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("another cdo-before-after run is using"),
        "{text}"
    );

    // `alsem --version` failing is a failed step too.
    std::fs::write(t.path("fix/A/fail-alsem---version"), "").unwrap();
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("base: alsem --version exited 3"), "{text}");
    std::fs::remove_file(t.path("fix/A/fail-alsem---version")).unwrap();

    // The working tree's build fails (the base is cached by now): named, and the
    // earlier VOID report in the reused --out is gone.
    let (code, text) = t.run(&["--out", &out, &t.c1, "."], &[("BA_CARGO_FAIL", "1")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("the working tree's build failed"), "{text}");
    assert!(!t.path("out/report.json").exists() && !t.path("out/report.md").exists());
}

/// ⟨TLS-92⟩ Moves of fingerprint MULTIPLICITY are reported. Base and head have
/// the same fingerprints `fx`, `fy` and `fw` and the same detector, so before
/// TLS-92 the report read "nothing moved" for them:
/// - `fx` goes from 2 findings to 1 and `fy` from 1 to 2 (a merge under one
///   fingerprint, a split under another);
/// - `fw` keeps 2 findings but swaps one member (`w2` for `w3`);
/// - `fn` is added on head with 2 findings, which a kept-only check missed
///   (review r1, Fable: ENG-101's fix B splits a group into new fingerprints);
/// - the singleton `fs` is kept and must stay out of both lists.
///
/// Mutations (2026-11-18): `multiplicity_moved` over `pb - ph` instead of
/// `pb | ph` -> empty (red). Review r1: over `pb & ph` (kept only) -> no `fn`
/// (red); the members comparison dropped -> no `fw` (red). Each restored, green.
#[test]
fn before_after_reports_a_multiplicity_change() {
    let t = Ba::new();
    let rows = |r: &[(&str, &str)]| -> String {
        let r: Vec<Value> = r
            .iter()
            .map(|(fp, id)| json!({"detector": "d55", "fingerprint": fp, "id": id}))
            .collect();
        json!({"payload": {"findings": r}}).to_string()
    };
    let base = rows(&[
        ("fx", "x1"),
        ("fx", "x2"),
        ("fy", "y1"),
        ("fw", "w1"),
        ("fw", "w2"),
        ("fs", "s1"),
    ]);
    let head = rows(&[
        ("fx", "x1"),
        ("fy", "y1"),
        ("fy", "y2"),
        ("fw", "w1"),
        ("fw", "w3"),
        ("fs", "s1"),
        ("fn", "n1"),
        ("fn", "n2"),
    ]);
    for (side, v) in [("A", &base), ("B", &head)] {
        std::fs::write(t.path(&format!("fix/{side}/analyze-primary.json")), v).unwrap();
        std::fs::write(t.path(&format!("fix/{side}/analyze-all.json")), v).unwrap();
    }
    let out = t.out("out");
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    let rep = t.report("out");
    for scope in ["analyze-primary", "analyze-all"] {
        let f = &rep["findings"][scope];
        assert_eq!(f["total"], json!([6, 8]), "{scope}: {f}");
        assert_eq!(f["distinct"], json!([4, 5]), "{scope}: {f}");
        assert_eq!(f["fingerprints"]["added"], json!(["fn"]), "{scope}: {f}");
        assert_eq!(
            f["groups"],
            json!({"base": [["d55", "fw", 2], ["d55", "fx", 2]],
                   "head": [["d55", "fn", 2], ["d55", "fw", 2], ["d55", "fy", 2]]}),
            "{scope}: {f}"
        );
        assert_eq!(
            f["multiplicity_moved"],
            json!([
                ["d55", "fn", 0, 2],
                ["d55", "fx", 2, 1],
                ["d55", "fy", 1, 2]
            ]),
            "{scope}: {f}"
        );
        assert_eq!(
            f["members_moved"],
            json!([["d55", "fw", 2]]),
            "{scope}: {f}"
        );
    }
    let md = std::fs::read_to_string(t.path("out/report.md")).unwrap();
    assert!(
        md.contains("**finding count changed** under 3 shared fingerprint(s)")
            && md.contains("d55 fx: 2 -> 1 findings")
            && md.contains("d55 fn: 0 -> 2 findings")
            && md.contains("**finding ids changed** under 1 shared fingerprint(s)")
            && md.contains("d55 fw: 2 findings")
            && md.contains("distinct 4 -> 5; shared by more than one finding: 2 -> 3"),
        "{md}"
    );
}

/// ⟨TLS-190⟩ A step whose window a host suspend overlapped (head's aldump
/// writes a suspend line while it runs) has no time result: `seconds` null and
/// `void` in meta.json, and report.md says `VOID timings`; the moves are still
/// compared and the exit is 0. The negative side first: the same step writes a
/// suspend line that ended 10 minutes before (far outside every window, so no
/// load can bring it within PAD): every step keeps its seconds, no `void`.
///
/// Planned proofs: `record_seconds` skipping its window check (always the
/// seconds) -> head's `callgraph-stats` has seconds and no `void` (red); the
/// window check made to void on any suspend line in the log -> the negative
/// run has a `void` (red).
#[test]
fn before_after_voids_a_timing_a_suspend_overlapped() {
    let t = Ba::new();
    std::fs::write(t.path("fix/B/sleep-line-old"), "").unwrap();
    let (code, text) = t.run(&["--out", &t.out("out0"), &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    let rep = t.report("out0");
    for side in ["base", "head"] {
        assert!(rep[side].get("void").is_none(), "{side}: {}", rep[side]);
        let secs = rep[side]["seconds"].as_object().unwrap();
        assert!(
            !secs.is_empty() && secs.values().all(Value::is_number),
            "{side}: {secs:?}"
        );
    }
    assert!(
        std::fs::read_to_string(t.path("sleep.jsonl"))
            .unwrap()
            .contains("\"seconds\":300"),
        "precondition: the old line was written"
    );
    std::fs::remove_file(t.path("fix/B/sleep-line-old")).unwrap();
    std::fs::write(t.path("fix/B/sleep-line"), "").unwrap();
    let (code, text) = t.run(&["--out", &t.out("out1"), &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "the exit is unchanged: {text}");
    let rep = t.report("out1");
    let head = &rep["head"];
    assert_eq!(head["seconds"]["callgraph-stats"], Value::Null, "{head}");
    assert_eq!(head["void"]["callgraph-stats"]["source"], "log", "{head}");
    assert!(
        text.contains("callgraph-stats: its timing is VOID: VOID: host suspended"),
        "{text}"
    );
    assert_eq!(
        rep["findings"]["analyze-primary"]["moved"],
        json!({"d1": [2, 1], "d2": [1, 0], "d3": [0, 1]}),
        "the moves are still compared"
    );
    let md = std::fs::read_to_string(t.path("out1/report.md")).unwrap();
    assert!(
        md.contains("  - VOID timings: ") && md.contains("callgraph-stats"),
        "{md}"
    );
}

/// ⟨TLS-92 review r1, sol⟩ The cases a fingerprint-set comparison alone cannot
/// see, each on its own:
/// - same fingerprint set, same total, same detector count: `fa` 2 -> 1 and
///   `fb` 1 -> 2;
/// - a group of 2 split into two NEW singletons (ENG-101's fix B): `fz` 2 -> 0;
/// - a group whose findings have no `id` (`fq`, `A,B -> A,C`): its members are
///   reported unknown, never unchanged;
/// - a fingerprint carrying another detector on head (`fd`: d55 -> d54): flagged.
///
/// Mutations (2026-11-18): the `no_id` exclusion dropped -> `fq` reads as an
/// unchanged group (no `members_unknown`; red); the detector set reduced to
/// one side's detector -> no `detector_mismatch` (red). Each restored, green.
/// Review r2 (2026-11-19): `multiplicity_moved` computed only when the
/// fingerprint set changed (`pb != ph and ...`) -> the same-set run misses
/// `fa` 2 -> 1 and `fb` 1 -> 2 (red); restored, green.
#[test]
fn before_after_reports_what_the_fingerprint_set_hides() {
    let t = Ba::new();
    let rows = |r: &[(&str, &str, Option<&str>)]| -> String {
        let r: Vec<Value> = r
            .iter()
            .map(|(det, fp, id)| match id {
                Some(id) => json!({"detector": det, "fingerprint": fp, "id": id}),
                None => json!({"detector": det, "fingerprint": fp}),
            })
            .collect();
        json!({"payload": {"findings": r}}).to_string()
    };
    let base = rows(&[
        ("d55", "fa", Some("a1")),
        ("d55", "fa", Some("a2")),
        ("d55", "fb", Some("b1")),
        ("d55", "fz", Some("z1")),
        ("d55", "fz", Some("z2")),
        ("d55", "fq", None),
        ("d55", "fq", None),
        ("d55", "fd", Some("d1")),
    ]);
    let head = rows(&[
        ("d55", "fa", Some("a1")),
        ("d55", "fb", Some("b1")),
        ("d55", "fb", Some("b2")),
        ("d55", "fz1", Some("z1")),
        ("d55", "fz2", Some("z2")),
        ("d55", "fq", None),
        ("d55", "fq", None),
        ("d54", "fd", Some("d1")),
    ]);
    for (side, v) in [("A", &base), ("B", &head)] {
        std::fs::write(t.path(&format!("fix/{side}/analyze-primary.json")), v).unwrap();
        std::fs::write(t.path(&format!("fix/{side}/analyze-all.json")), v).unwrap();
    }
    let out = t.out("out");
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    let f = &t.report("out")["findings"]["analyze-primary"];
    assert_eq!(f["total"], json!([8, 8]), "{f}");
    assert_eq!(
        f["multiplicity_moved"],
        json!([
            ["d55", "fa", 2, 1],
            ["d55", "fb", 1, 2],
            ["d55", "fz", 2, 0]
        ]),
        "{f}"
    );
    assert_eq!(f["members_moved"], json!([]), "{f}");
    assert_eq!(f["members_unknown"], json!([["d55", "fq", 2, 2]]), "{f}");
    assert_eq!(f["detector_mismatch"], json!([["d54/d55", "fd"]]), "{f}");
    let md = std::fs::read_to_string(t.path("out/report.md")).unwrap();
    assert!(
        md.contains("**ids unknown** under 1 shared fingerprint(s)")
            && md.contains("**detector mismatch** under 1 fingerprint(s)"),
        "{md}"
    );

    // The same-set case alone (review r2, sol: above, `fz` and `fd` change the
    // set and the detector counts in the same run): same fingerprints, same
    // total, same detector count, only the counts per fingerprint move.
    let base = rows(&[
        ("d55", "fa", Some("a1")),
        ("d55", "fa", Some("a2")),
        ("d55", "fb", Some("b1")),
    ]);
    let head = rows(&[
        ("d55", "fa", Some("a1")),
        ("d55", "fb", Some("b1")),
        ("d55", "fb", Some("b2")),
    ]);
    for (side, v) in [("A", &base), ("B", &head)] {
        std::fs::write(t.path(&format!("fix/{side}/analyze-primary.json")), v).unwrap();
        std::fs::write(t.path(&format!("fix/{side}/analyze-all.json")), v).unwrap();
    }
    let out = t.out("same-set");
    let (code, text) = t.run(&["--out", &out, &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    let f = &t.report("same-set")["findings"]["analyze-primary"];
    assert_eq!(f["total"], json!([3, 3]), "{f}");
    assert_eq!(
        f["multiplicity_moved"],
        json!([["d55", "fa", 2, 1], ["d55", "fb", 1, 2]]),
        "the same-set count changes were missed: {f}"
    );
}

/// The measurement runs only inside the CDO slot: held by another, the run
/// waits, and gives up at `--slot-timeout` without measuring anything (the
/// builds come before the slot, so they are done).
///
/// Mutation (2026-11-15): `take_slot` accepting any exit (`if rc not in (0, 4)`
/// -> `if False`) -> the run measures under the other holder's slot and exits 0.
#[test]
fn before_after_measures_only_inside_the_slot() {
    let t = Ba::new();
    let mut hold = Hold::new(&t, "");
    let out = t.out("out");
    let (code, text) = t.run(&["--slot-timeout", "2", "--out", &out, &t.c1, &t.c2], &[]);
    hold.end();
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("the CDO slot was not taken"), "{text}");
    assert!(!t.log().contains("fingerprint"), "{}", t.log());
}

/// ⟨TLS-89⟩ A build still running when its timed hold is to begin: the run
/// measures nothing, says why, fails, and frees the slot it took. The stand-in
/// build is bash through a symlink named `t89b<test pid>` (unique: `pgrep -x`
/// sees the whole machine).
///
/// Mutation (2026-11-18): the `rc == 6` branch of `take_slot` dropped -> the
/// generic "the CDO slot was not taken" message instead (red); restored, green.
#[test]
fn before_after_measures_nothing_beside_a_build() {
    let t = Ba::new();
    let name = format!("t89b{}", std::process::id());
    let fake = t.path(&name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    // One process: the builtin `read` waits on a pipe nobody writes, so killing
    // it leaves no `sleep` child holding the test's output (a nextest leak).
    let build = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(&mut crate::clean_env::command(&fake))
            .args(["-c", "read -t 600 _ || true"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let out = t.out("out");
    let (code, text) = t.run(
        &["--out", &out, &t.c1, &t.c2],
        &[
            ("CDO_SLOT_BUILD_NAMES", name.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "1"),
        ],
    );
    drop(build);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("the timed hold was refused"), "{text}");
    assert!(!t.log().contains("fingerprint"), "{}", t.log());
    let status = crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .arg(t.path("repo/scripts/cdo-slot"))
        .arg("status")
        .env("CDO_SLOT_DIR", t.path("slot"))
        .output()
        .unwrap();
    assert_eq!(
        status.status.code(),
        Some(0),
        "the slot stays held: {status:?}"
    );
}

/// ⟨TLS-426⟩ The same build beside it in a `scripts/build-host run` (server1 is x86-64 and
/// takes two runs at once): it waits for nobody, takes an untimed hold and compares the
/// outputs without seconds.
#[test]
fn before_after_finishes_beside_a_build_under_build_host() {
    let t = Ba::new();
    let name = format!("t426{}", std::process::id());
    let fake = t.path(&name);
    std::os::unix::fs::symlink("/bin/bash", &fake).unwrap();
    let build = crate::cdo_slot::Reap(
        crate::cdo_slot::owned(&mut crate::clean_env::command(&fake))
            .args(["-c", "read -t 600 _ || true"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let out = t.out("out");
    let (code, text) = t.run(
        &["--out", &out, &t.c1, &t.c2],
        &[
            ("ALSEM_BUILD_HOST_RUN", "20261220T000000Z-l1-1"),
            ("CDO_SLOT_BUILD_NAMES", name.as_str()),
            ("CDO_SLOT_TIMED_WAIT_S", "1"),
        ],
    );
    drop(build);
    assert_eq!(code, Some(0), "{text}");
    let rep = t.report("out");
    for side in ["base", "head"] {
        assert_eq!(rep[side]["timed"], json!(false), "{side}: {rep}");
    }
    let log = t.log();
    assert!(log.contains("slot: held by before-after"), "{log}");
    assert!(!log.contains("timed by"), "{log}");
}

/// Run inside a hold it shares (the holder's `CDO_SLOT_TOKEN`, as under
/// `cdo-slot run` or `land`), it measures and leaves that hold in place.
///
/// Mutation (2026-11-15): the release made unconditional (`if owned:` ->
/// `if True:`) -> the outer hold is gone after the run.
#[test]
fn before_after_keeps_a_hold_it_shares() {
    let t = Ba::new();
    let mut hold = Hold::new(&t, "tok-ba");
    let out = t.out("out");
    let (code, text) = t.run(
        &["--out", &out, &t.c1, &t.c2],
        &[("CDO_SLOT_TOKEN", "tok-ba")],
    );
    let status = crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .arg(t.path("repo/scripts/cdo-slot"))
        .arg("status")
        .env("CDO_SLOT_DIR", t.path("slot"))
        .output()
        .unwrap();
    hold.end();
    assert_eq!(code, Some(0), "{text}");
    assert!(t.log().contains("slot: held by other"), "{}", t.log());
    assert_eq!(status.status.code(), Some(1), "{status:?}");
}

const WAITS: &str = "cdo-before-after: waiting for the CDO timing to end";

/// ⟨TLS-327⟩ It checks in before it runs cargo at all. With no `CARGO_TARGET_DIR` its
/// first call is `cargo metadata`: while another owner's timing runs, that does not start
/// either. (The stub answers `metadata` with nothing: exit 2.) A dry run that knows the
/// folder runs no more than `cargo -V`, and that waits too.
///
/// Proofs of every TLS-327 test (with Edit, each reverted):
/// /work/.al-sem/tools-notes/tls327/proofs.md.
#[test]
fn before_after_checks_in_before_any_cargo() {
    let t = Ba::new();
    let (c1, c2) = (t.c1.as_str(), t.c2.as_str());
    let no_folder = [("CARGO_TARGET_DIR", "")];
    for (args, env, exit, first) in [
        (&[c1, c2][..], &no_folder[..], 2, "cargo metadata"),
        (&["--dry-run", c1, c2], &[], 0, "cargo -V"),
    ] {
        t.clear_log();
        let timing = t.timing();
        let mut run = t.spawn(args, env);
        let calls = || t.log() + &t.read("calls.log.versions");
        until(60, "it never waited for the timing", || {
            t.read("run.log").contains(WAITS)
        });
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert_eq!(calls(), "", "cargo ran under the timing: {args:?}");
        drop(timing);
        let code = run.wait().unwrap().code();
        assert_eq!(code, Some(exit), "{}", t.read("run.log"));
        assert!(calls().starts_with(first), "{}", calls());
    }
}

/// ⟨TLS-327⟩ A check-in that fails (here: no record could be made, exit 5) is no
/// admission: exit 1, and no cargo call at all.
#[test]
fn before_after_stops_when_its_check_in_is_refused() {
    let t = Ba::new();
    t.fake_slot("enter", "exit 5");
    let (code, text) = t.run(&[&t.c1, &t.c2], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not admitted"), "{text}");
    assert_eq!(t.log() + &t.read("calls.log.versions"), "", "{text}");
}

/// ⟨TLS-327⟩ The one lock wait that is not quiet: a cached build's, for its folder's heal
/// lock. The run stays counted there, so another's timing waits for it, and starts only
/// when the run has built.
#[test]
fn before_after_counts_as_a_build_in_the_caches_heal_wait() {
    let t = Ba::new();
    let (code, text) = t.run(&[&t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    let lock = t.forget_cached().with_file_name(".heal-release-fast.lock");
    let holder = t.hold_lock(&lock);
    t.clear_log();
    let mut run = t.spawn(&[&t.c1, &t.c2], &[]);
    until(60, "it never waited for the heal lock", || {
        t.read("run.log").contains("s for the heal lock of")
    });
    let sleeper = t.sleeper();
    let pid = sleeper.id().to_string();
    let args = [
        "acquire", "lane", "a timing", "--wait", "--bind", &pid, "--timed",
    ];
    let mut acq = t.slot("timer", &args, &[]);
    let counted = format!("PID {} (entry)", run.id());
    until(60, "the timing did not wait for the run", || {
        t.read("slot.log").contains(&counted)
    });
    assert!(acq.try_wait().unwrap().is_none(), "the timing started");
    assert!(
        !t.log().contains("cargo build"),
        "precondition: {}",
        t.log()
    );
    drop(holder);
    let code = ends_within(&mut acq, 90, "the timing never started");
    assert_eq!(code, Some(0), "{}", t.read("slot.log"));
    assert!(t.log().contains("cargo build"), "it started past the run");
    drop(sleeper);
    let code = run.wait().unwrap().code();
    assert_eq!(code, Some(0), "{}", t.read("run.log"));
}

/// ⟨TLS-327⟩ An error while the in-flight record is removed still frees the heal lock and
/// the build lock: seen from inside the process, whose end would free them anyway.
#[test]
fn before_after_frees_its_locks_when_the_cleanup_fails() {
    let t = Ba::new();
    let script = t.path("repo/scripts/cdo-before-after");
    std::fs::rename(&script, t.path("repo/scripts/ba.real")).unwrap();
    let harness = r#"
import fcntl, importlib.machinery as m, importlib.util as u, os, sys
here = os.path.dirname(os.path.abspath(__file__))
l = m.SourceFileLoader("ba", os.path.join(here, "ba.real"))
ba = u.module_from_spec(u.spec_from_loader("ba", l))
l.exec_module(ba)
def broken(dirs, owner):
    raise OSError("the record stays")
ba.speed.target_heal.inflight_end = broken
repo, target = os.path.dirname(here), os.environ["CARGO_TARGET_DIR"]
os.makedirs(target)
build = os.path.join(target, "build.lock")
try:
    with ba.build_folder(repo, build, target, "release-fast", repo):
        print("held")
except OSError as e:
    print(e)
for lock in (build, os.path.join(target, ".heal-release-fast.lock")):
    with open(lock) as f:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
print("free")
"#;
    std::fs::write(&script, harness).unwrap();
    let (code, text) = t.run(&[], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("held\nthe record stays\nfree\n"), "{text}");
}

/// ⟨TLS-327⟩ `--out` as the folder the working tree is built in, through a link: the two
/// locks have two names, so the run does not wait for itself. It runs to its report.
#[test]
fn before_after_takes_the_heads_build_folder_as_out() {
    let t = Ba::new();
    std::fs::write(t.path("repo/side.txt"), "C\n").unwrap();
    std::fs::create_dir_all(t.path("target/before-after-head")).unwrap();
    std::os::unix::fs::symlink(t.path("target/before-after-head"), t.path("link")).unwrap();
    let mut run = t.spawn(&["--out", &t.out("link"), &t.c1], &[]);
    let code = ends_within(&mut run, 60, "it waits for its own lock");
    let text = t.read("run.log");
    assert_eq!(code, Some(0), "{text}");
    for file in ["report.md", "release-fast/alsem"] {
        let path = t.path("target/before-after-head").join(file);
        assert!(path.exists(), "no {file}: {text}");
    }
}

/// ⟨TLS-327⟩ Every lock it waits for: the binary cache's, the working tree's build lock
/// and heal lock, and with `--census` the sources' and the test build's. Parked on it, a
/// timing starts without waiting for the run; the lock free again, the run gives every
/// lock back, waits for the timing, and builds only when that has ended.
#[test]
fn before_after_gives_its_locks_back_for_a_timing() {
    let head = "target/before-after-head";
    let heal = format!("{head}/.heal-release-fast.lock");
    let build = format!("{head}/.before-after.lock");
    let census = "before-after/target/.before-after-census.lock";
    let census_heal = "before-after/target/.heal-cdo.lock";
    for (held, also, with_census) in [
        ("cache/lock", None, false),
        (build.as_str(), Some(heal.as_str()), false),
        (&heal, Some(&build), false),
        ("before-after/lock", None, true),
        (census, Some(census_heal), true),
    ] {
        let t = Ba::new();
        let mut args = vec![t.c1.as_str(), "."];
        if with_census {
            args.push("--census");
        }
        std::fs::write(t.path("repo/side.txt"), "C\n").unwrap();
        let holder = t.hold_lock(&t.path(held));
        let mut run = t.spawn(&args, &[]);
        parked(&t.path("slot"), run.id(), &t.path(held));
        let before = t.log();
        let timing = t.timing();
        drop(holder);
        until(60, "it never waited for the timing after the lock", || {
            t.read("run.log").contains(WAITS)
        });
        std::thread::sleep(std::time::Duration::from_secs(1));
        for lock in [Some(held), also].into_iter().flatten() {
            assert!(
                lock_free(&t.path(lock)),
                "{held}: it waited for the timing holding {lock}: {}",
                t.read("run.log")
            );
        }
        assert_eq!(t.log(), before, "{held}: cargo ran under the timing");
        drop(timing);
        let code = run.wait().unwrap().code();
        assert_eq!(code, Some(0), "{held}: {}", t.read("run.log"));
    }
}

/// ⟨TLS-327⟩ Built, it is quiet while it queues for its own hold: the holder's own timing
/// starts (exit 4: the hold is already the holder's) and is not refused as a cycle (exit 6)
/// on the queued run.
#[test]
fn before_after_is_quiet_while_it_queues_for_its_hold() {
    let t = Ba::new();
    let bound = t.sleeper();
    let pid = bound.id().to_string();
    // A hold by hand: the holder's session shares it with its timing.
    let mut hold = t.slot("holder", &["acquire", "holder", "a hold"], &[]);
    let code = ends_within(&mut hold, 30, "no hold");
    assert_eq!(code, Some(0), "{}", t.read("slot.log"));
    let _run = t.spawn(&[&t.c1, &t.c2], &[]);
    until(60, "it never queued for the slot", || {
        std::fs::read_dir(t.path("slot/queue")).is_ok_and(|d| d.count() > 0)
    });
    let args = ["acquire", "holder", "a timing", "--bind", &pid, "--timed"];
    let mut timed = t.slot("holder", &args, &[]);
    let code = ends_within(
        &mut timed,
        90,
        "the holder's timing waited for the queued run",
    );
    assert_eq!(code, Some(4), "{}", t.read("slot.log"));
}

/// ⟨TLS-327⟩ In a small container no build starts beside another's hold: exit 69,
/// with nothing replaced, reset or marked. The hold's token builds, and binaries that are
/// cached need no build, so they are not refused (the run then waits for the slot).
#[test]
fn before_after_builds_nothing_beside_a_small_containers_hold() {
    let t = Ba::new();
    let c17 = crate::cdo_slot::container_of(17);
    let small = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    std::fs::write(t.path("repo/side.txt"), "C\n").unwrap();
    let not_run = |what: &str, (code, text): (Option<i32>, String)| {
        assert_eq!(code, Some(69), "{what}: {text}");
        let why =
            "cdo-before-after: NOT RUN: a build was not started: the CDO slot is held by other";
        assert!(text.contains(why), "{what}: {text}");
        assert_eq!(t.log(), "", "{what} built: {text}");
    };

    // The binary cache: the sources of an earlier build stay.
    let kept = t.path("cache/build/src/kept");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, "").unwrap();
    let _hold = Hold::new(&t, "tok-327");
    not_run("the cache", t.run(&[&t.c1, &t.c2], &[small]));
    assert!(kept.exists(), "the cache's sources were replaced");
    // The hold's own run builds.
    let own = [small, ("CDO_SLOT_TOKEN", "tok-327")];
    let (code, text) = t.run(&[&t.c1, &t.c2], &own);
    assert_eq!(code, Some(0), "{text}");
    // Cached by now: no build, no refusal; it waits for the slot and gives up.
    let (code, text) = t.run(&["--slot-timeout", "2", &t.c1, &t.c2], &[small]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("the CDO slot was not taken"), "{text}");

    // The working tree: a damaged output there is not reset for a build that won't run.
    t.clear_log();
    let planted = t.path("target/before-after-head/release-fast/deps/libz-planted.rlib");
    std::fs::create_dir_all(planted.parent().unwrap()).unwrap();
    std::fs::write(&planted, "").unwrap();
    // The holder's session is not the hold's own run: only its token is.
    let session = [small, ("CLAUDE_CODE_SESSION_ID", "other")];
    not_run("the working tree", t.run(&[&t.c1], &session));
    assert!(planted.exists(), "the working tree's folder was reset");

    // The census's sources: a half-made copy stays.
    let half = t.path(&format!("before-after/src-{}/half", t.c1));
    std::fs::create_dir_all(half.parent().unwrap()).unwrap();
    std::fs::write(&half, "").unwrap();
    not_run("the census", t.run(&["--census", &t.c1, &t.c2], &[small]));
    assert!(half.exists(), "the census's sources were replaced");

    // A hold that is timed refuses too: its timing may be refused, and the hold stays.
    let timed = "echo 'held=1 own=0 timed=1 small=1'; echo 'held by other (x)'; exit 0";
    t.fake_slot("probe", timed);
    not_run("a timed hold", t.run(&["--census", &t.c1, &t.c2], &[]));

    // An answer that cannot be read is never "free", in a large container too.
    t.fake_slot("probe", "echo garbage; exit 0");
    let (code, text) = t.run(&["--census", &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(69), "{text}");
    assert!(
        text.contains("gave no answer it can read ('garbage')"),
        "{text}"
    );
    assert_eq!(t.log(), "", "{text}");
}

/// `cdo-slot status` of `t`'s slot folder reads free (exit 0).
fn slot_is_free(t: &Ba) -> bool {
    crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
        .arg(t.path("repo/scripts/cdo-slot"))
        .arg("status")
        .env("CDO_SLOT_DIR", t.path("slot"))
        .output()
        .is_ok_and(|o| o.status.code() == Some(0))
}

/// ⟨TLS-327⟩ The same for a hold that begins while the run waits for its last lock, the
/// heal lock: exit 69, no build, no marker, and no in-flight record (the next run would
/// reset a healthy folder for it).
#[test]
fn before_after_asks_again_after_its_last_lock_wait() {
    let c17 = crate::cdo_slot::container_of(17);
    let small = ("CDO_GATE_CGROUP", c17.path().to_str().unwrap());
    for (what, with_census) in [("cache", false), ("head", false), ("census", true)] {
        let t = Ba::new();
        std::fs::write(t.path("repo/side.txt"), "C\n").unwrap();
        let mut args = vec![t.c1.as_str(), "."];
        if with_census {
            args.push("--census");
        }
        // A first run makes the folders; the cache case then forgets the binaries.
        let (code, text) = t.run(&args, &[small]);
        assert_eq!(code, Some(0), "{what}: {text}");
        let profile = match what {
            "cache" => t.forget_cached(),
            "head" => t.path("target/before-after-head/release-fast"),
            _ => t.path("before-after/target/cdo"),
        };
        let (target, name) = (profile.parent().unwrap(), profile.file_name().unwrap());
        let lock = target.join(format!(".heal-{}.lock", name.to_str().unwrap()));
        let holder = t.hold_lock(&lock);
        // ⟨TLS-370⟩ The first run's timed hold ends with it (its own release is
        // refused while its timing runs), a keeper poll later: the order, not
        // the poll's timing, is what this test is about.
        until(10, "the first run's hold never ended", || slot_is_free(&t));
        let mut run = t.spawn(&args, &[small]);
        until(60, "it never waited for the heal lock", || {
            t.read("run.log").contains("s for the heal lock of")
        });
        let before = t.log();
        let _hold = Hold::new(&t, "");
        drop(holder);
        let code = run.wait().unwrap().code();
        let text = t.read("run.log");
        assert_eq!(code, Some(69), "{what}: {text}");
        assert_eq!(t.log(), before, "{what}: built beside the hold: {text}");
        assert!(
            !target.join(".cdo-speed-building").exists(),
            "{what}: marked: {text}"
        );
        let records = std::fs::read_dir(profile.join(".heal-inflight")).unwrap();
        assert_eq!(records.count(), 0, "{what}: an in-flight record is left");
    }
}

/// ⟨TLS-327⟩ Off x86-64 it compares the same outputs under an untimed hold. Every
/// `seconds` is null with a status of its own; a suspend meanwhile (`sleep-line`) is not
/// mentioned, and nothing says VOID.
#[test]
fn before_after_compares_without_seconds_off_x86_64() {
    let t = Ba::new();
    std::fs::write(t.path("fix/B/sleep-line"), "").unwrap();
    let out = t.out("out");
    let args = ["--census", "--out", &out, &t.c1, &t.c2];
    let (code, text) = t.run_on("aarch64", "repo", &args, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        t.path("sleep.jsonl").exists(),
        "precondition: a suspend line during the run"
    );
    let rep = t.report("out");
    for side in ["base", "head"] {
        let meta: Value = serde_json::from_str(&t.read(&format!("out/{side}/meta.json"))).unwrap();
        for m in [&rep[side], &meta] {
            assert_eq!(m["timed"], json!(false), "{m}");
            assert_eq!(m["timing"], json!("not timed on this host"), "{m}");
            assert!(m.get("void").is_none(), "{m}");
            assert_eq!(
                m["seconds"],
                json!({"fingerprint": null, "analyze-primary": null, "analyze-all": null,
                       "callgraph-stats": null, "census": null}),
                "{m}"
            );
        }
    }
    assert_eq!(rep["void"], Value::Null);
    assert_eq!(
        rep["findings"]["analyze-primary"]["moved"],
        json!({"d1": [2, 1], "d2": [1, 0], "d3": [0, 1]})
    );
    let md = t.read("out/report.md");
    assert_eq!(md.matches("| not timed on this host").count(), 2, "{md}");
    for word in ["VOID", "suspend", "seconds"] {
        assert!(!md.contains(word) && !text.contains(word), "{word}: {text}");
    }
    // Held, and not timed.
    let log = t.log();
    assert_eq!(
        log.matches("slot: held by before-after").count(),
        2,
        "{log}"
    );
    assert!(!log.contains("timed by"), "{log}");
    // The dry run answers there too.
    let (code, text) = t.run_on("aarch64", "repo", &["--dry-run", &t.c1, &t.c2], &[]);
    assert_eq!(code, Some(0), "{text}");
}

/// ⟨TLS-323⟩ On a machine off x86-64 with an entry in master's scripts/timed-hosts, every
/// build uses the entry's number of jobs (⟨TLS-516⟩ or a smaller one of the caller's), and
/// cdo-speed starts none beside another run's hold (exit 69); cdo-before-after still times
/// nothing. On x86-64 neither is so.
#[test]
fn laptop_builds_use_the_entrys_jobs_and_never_start_beside_a_hold() {
    let t = Ba::new();
    let entry = crate::timed_host::entry("open", "q-1");
    std::fs::write(
        t.path("repo/scripts/timed-hosts"),
        format!("# x\n[{entry}]\n"),
    )
    .unwrap();
    let c3 = t.commit("repo");
    t.git("repo", &["branch", "-M", "master"]);
    std::fs::rename(t.path("bin/cargo"), t.path("bin/cargo.real")).unwrap();
    let wrapper = "#!/bin/sh\necho \"$1 ${CARGO_BUILD_JOBS:-none}\" >> \"$BA_LOG.jobs\"\nexec \"$0.real\" \"$@\"\n";
    std::fs::write(t.path("bin/cargo"), wrapper).unwrap();
    let exe = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(t.path("bin/cargo"), exe).unwrap();
    let jobs = || -> Vec<String> {
        let text = t.read("calls.log.jobs");
        let _ = std::fs::remove_file(t.path("calls.log.jobs"));
        let builds = text.lines().filter(|l| l.starts_with("build "));
        builds.map(str::to_owned).collect()
    };
    let c17 = crate::cdo_slot::container_of(17);
    let env = [
        ("CDO_GATE_CGROUP", c17.path().to_str().unwrap()),
        ("KRAKEN_TARGET", "host:test"),
    ];
    // `cdo-speed --warm <c3>` with cdo-before-after's environment.
    let warm_with = |machine: &str, more: &[(&str, &str)]| {
        let like = t.cmd(machine, "repo", &[], &[&env[..], more].concat());
        let mut cmd = crate::clean_env::command("python3");
        for (k, v) in like.get_envs() {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let out = cmd
            .arg(t.path("repo/scripts/cdo-speed"))
            .args(["--warm", &c3])
            .current_dir(t.path("repo"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.code(), text)
    };
    let warm = |machine: &str| warm_with(machine, &[]);

    let hold = Hold::new(&t, "");
    let (code, text) = warm("aarch64");
    assert_eq!(code, Some(69), "{text}");
    assert!(text.contains("cdo-speed: NOT RUN: "), "{text}");
    assert_eq!(jobs(), Vec::<String>::new(), "{text}");
    drop(hold);
    let (mut code, mut text) = (None, String::new());
    until(20, "the hold never ended", || {
        (code, text) = warm("aarch64");
        code != Some(69)
    });
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(jobs(), ["build 2"], "{text}");
    // ⟨TLS-516⟩ The caller's own smaller number counts; a larger or unclear one does not.
    for (mine, want) in [
        ("1", "build 1"),
        ("9", "build 2"),
        ("0", "build 2"),
        ("default", "build 2"),
    ] {
        t.forget_cached();
        let (code, text) = warm_with("aarch64", &[("CARGO_BUILD_JOBS", mine)]);
        assert_eq!(code, Some(0), "{mine}: {text}");
        assert_eq!(jobs(), [want], "{mine}: {text}");
    }

    let out = t.out("out");
    let args = ["--out", &out, &t.c1, &t.c2];
    let (code, text) = t.run_on("aarch64", "repo", &args, &env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(jobs(), ["build 2", "build 2"], "{text}");
    assert_eq!(t.report("out")["base"]["timed"], json!(false));
    // ⟨TLS-516⟩ cdo-before-after keeps the caller's own smaller number, not a larger one.
    for (mine, want) in [("1", "build 1"), ("9", "build 2")] {
        t.forget_cached();
        let out = t.out(&format!("out{mine}"));
        let args = ["--out", &out, "--fresh-base", &t.c1, &t.c2];
        let env = [env[0], env[1], ("CARGO_BUILD_JOBS", mine)];
        let (code, text) = t.run_on("aarch64", "repo", &args, &env);
        assert_eq!(code, Some(0), "{mine}: {text}");
        assert_eq!(jobs(), [want, want], "{mine}: {text}");
    }

    t.forget_cached();
    let _hold = Hold::new(&t, "");
    let (code, text) = warm("x86_64");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(jobs(), ["build none"], "{text}");
}

/// A slot hold by "other", bound to a sleeper; `token` ("" for none) is the
/// holder's token. The sleeper is killed at `end` or drop, which ends the hold.
struct Hold(std::process::Child);

impl Hold {
    fn new(t: &Ba, token: &str) -> Hold {
        let sleeper = crate::cdo_slot::owned(std::process::Command::new("sleep").arg("120"))
            .spawn()
            .unwrap();
        let mut cmd = crate::clean_env::command("bash");
        crate::cdo_slot::owned(&mut cmd)
            .arg(t.path("repo/scripts/cdo-slot"))
            .args(["acquire", "other", "test hold", "--bind"])
            .arg(sleeper.id().to_string())
            .env("CLAUDE_CODE_SESSION_ID", "other")
            .env("CDO_SLOT_DIR", t.path("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0");
        if !token.is_empty() {
            cmd.env("CDO_SLOT_TOKEN", token);
        }
        let held = cmd.output().unwrap();
        let hold = Hold(sleeper);
        assert!(held.status.success(), "{held:?}");
        hold
    }

    fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.end();
    }
}

/// ⟨TLS-387⟩ An untimed run (off x86-64) with `args` (`--out` from `out`, then `base`,
/// `head`): (how many engine commands ran for `side`, the output). Panics unless it exits 0.
fn untimed(
    t: &Ba,
    out: &str,
    args: &[&str],
    base: &str,
    head: &str,
    side: &str,
    env: &[(&str, &str)],
) -> (usize, String) {
    t.clear_log();
    let o = t.out(out);
    let mut all = vec!["--out", o.as_str()];
    all.extend_from_slice(args);
    all.extend([base, head]);
    let (code, text) = t.run_on("aarch64", "repo", &all, env);
    assert_eq!(code, Some(0), "{out}: {text}");
    let runs = t
        .log()
        .lines()
        .filter(|l| {
            [format!("alsem {side} "), format!("aldump {side} ")]
                .iter()
                .any(|p| l.starts_with(p.as_str()))
        })
        .filter(|l| !l.contains("--version"))
        .count();
    (runs, text)
}

/// ⟨TLS-387⟩ The cache's entries (`cache/ba-base/`).
fn base_entries(t: &Ba) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(t.path("cache/ba-base"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// ⟨TLS-387⟩ Where nothing is timed, a second run on the same key copies the base's outputs
/// instead of measuring them (no base command runs), says so on report.md's first lines, and
/// compares exactly as before. Each key input changed alone measures the base again: a
/// workspace edit, a `.app` (the workspace's and an ancestor's `.alpackages`), another base
/// binary, an engine setting, each of the four config files, this script or cdo-speed.
/// Never with --census, with
/// --fresh-base, or on a timed host (x86-64).
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls387/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn before_after_reuses_a_base_of_the_same_key_where_nothing_is_timed() {
    let t = Ba::new();
    let (c1, c2) = (t.c1.clone(), t.c2.clone());
    // As in a real workspace, git ignores the packages and the workspace's config: only the
    // key's own entries for them can see a change there (the edits hash cannot).
    std::fs::write(
        t.path("ws/.gitignore"),
        ".alpackages/\n.al-sem.json\n.al-call-hierarchy.json\nGenerated.al\nout-in/\n",
    )
    .unwrap();
    // A tracked link to a file outside: git sees the link, never its target's bytes.
    std::fs::write(t.path("outside.al"), "1\n").unwrap();
    std::os::unix::fs::symlink(t.path("outside.al"), t.path("ws/link.al")).unwrap();
    t.commit("ws");
    let (n, text) = untimed(&t, "o1", &[], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "the first run measures the base: {text}");
    assert_eq!(t.report("o1")["base_cached_from"], Value::Null);
    assert_eq!(base_entries(&t).len(), 1, "{text}");

    let (n, text) = untimed(&t, "o2", &[], &c1, &c2, "A", &[]);
    assert_eq!(n, 0, "the same key: no base command: {text}");
    let (r1, r2) = (t.report("o1"), t.report("o2"));
    for k in ["findings", "histogram", "void"] {
        assert_eq!(r1[k], r2[k], "{k}: the comparison is the measured one's");
    }
    assert_eq!(r2["base_cached_from"]["entry"], json!(base_entries(&t)[0]));
    assert!(
        r2["base"]["reused_from"]["run"].is_string(),
        "{}",
        r2["base"]
    );
    let md = t.read("o2/report.md");
    let head: Vec<&str> = md.lines().take(4).collect();
    assert!(
        head.iter().any(|l| l.starts_with("- base: cached from ")),
        "first lines: {head:?}"
    );

    // Never: --census, --fresh-base, a timed host.
    let (n, text) = untimed(&t, "o3", &["--census"], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "--census: {text}");
    let (n, text) = untimed(&t, "o4", &["--fresh-base"], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "--fresh-base: {text}");
    t.clear_log();
    let o = t.out("o5");
    let (code, text) = t.run(&["--out", &o, &c1, &c2], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        t.log()
            .lines()
            .filter(|l| l.starts_with("aldump A "))
            .count(),
        1,
        "a timed host measures the base: {text}"
    );

    // Each key input changed alone: measured, then cached again on the next run.
    let home = t.path("home");
    let ws = t.path("ws");
    type Change<'a> = (&'a str, Box<dyn Fn() + 'a>);
    let outside = t.path("outside.al");
    let copy = t.path("copy.app");
    let changes: [Change; 12] = [
        (
            "a workspace edit",
            Box::new(|| std::fs::write(ws.join("b.txt"), "b\n").unwrap()),
        ),
        (
            // The same files, another commit: the outputs may carry the commit.
            "a new workspace commit",
            Box::new(|| {
                t.git("ws", &["commit", "-q", "--allow-empty", "-m", "e"]);
            }),
        ),
        (
            "an ignored file",
            Box::new(|| std::fs::write(ws.join("Generated.al"), "g\n").unwrap()),
        ),
        (
            "a linked file's target",
            Box::new(|| std::fs::write(&outside, "2\n").unwrap()),
        ),
        (
            "a new .app",
            Box::new(|| {
                std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
                std::fs::write(ws.join(".alpackages/x.app"), "1").unwrap();
            }),
        ),
        (
            "a changed .app",
            Box::new(|| std::fs::write(ws.join(".alpackages/x.app"), "2").unwrap()),
        ),
        (
            "a .app linked to an identical copy",
            Box::new(|| {
                std::fs::write(&copy, "2").unwrap();
                std::fs::remove_file(ws.join(".alpackages/x.app")).unwrap();
                std::os::unix::fs::symlink(&copy, ws.join(".alpackages/x.app")).unwrap();
            }),
        ),
        (
            "~/.al-sem/config.json",
            Box::new(|| {
                std::fs::create_dir_all(home.join(".al-sem")).unwrap();
                std::fs::write(home.join(".al-sem/config.json"), "{}").unwrap();
            }),
        ),
        (
            "~/.al-call-hierarchy/config.json",
            Box::new(|| {
                std::fs::create_dir_all(home.join(".al-call-hierarchy")).unwrap();
                std::fs::write(home.join(".al-call-hierarchy/config.json"), "{}").unwrap();
            }),
        ),
        (
            "<ws>/.al-sem.json",
            Box::new(|| std::fs::write(ws.join(".al-sem.json"), "{}").unwrap()),
        ),
        (
            "<ws>/.al-call-hierarchy.json",
            Box::new(|| std::fs::write(ws.join(".al-call-hierarchy.json"), "{}").unwrap()),
        ),
        (
            "a config file's bytes",
            Box::new(|| std::fs::write(ws.join(".al-sem.json"), "{ }").unwrap()),
        ),
    ];
    for (i, (what, change)) in changes.iter().enumerate() {
        change();
        let (n, text) = untimed(&t, &format!("k{i}a"), &[], &c1, &c2, "A", &[]);
        assert_eq!(n, 4, "{what}: measured again: {text}");
        let (n, text) = untimed(&t, &format!("k{i}b"), &[], &c1, &c2, "A", &[]);
        assert_eq!(n, 0, "{what}: then cached: {text}");
    }
    // The code that measured it: this script and cdo-speed (the helper it loads).
    for s in ["cdo-before-after", "cdo-speed"] {
        let p = t.path(&format!("repo/scripts/{s}"));
        let mut text = std::fs::read_to_string(&p).unwrap();
        text.push_str("\n# an edit\n");
        std::fs::write(&p, text).unwrap();
        let (n, text) = untimed(&t, &format!("{s}-a"), &[], &c1, &c2, "A", &[]);
        assert_eq!(n, 4, "{s} edited: measured again: {text}");
        let (n, text) = untimed(&t, &format!("{s}-b"), &[], &c1, &c2, "A", &[]);
        assert_eq!(n, 0, "{s} edited: then cached: {text}");
    }
    let (n, text) = untimed(
        &t,
        "env",
        &[],
        &c1,
        &c2,
        "A",
        &[("AL_SEM_REACH_WORKERS", "3")],
    );
    assert_eq!(n, 4, "an engine setting: {text}");
    // Another base binary (side C builds other bytes; its outputs equal B's).
    let c3 = t.commit_side("C", "untrusted in app X: 8");
    let (n, text) = untimed(&t, "c3", &[], &c3, &c2, "C", &[]);
    assert_eq!(n, 4, "another base binary: {text}");

    // An ancestor's .alpackages: the workspace is a folder inside its git checkout.
    std::fs::create_dir_all(ws.join("sub")).unwrap();
    std::fs::write(ws.join("sub/s.txt"), "s\n").unwrap();
    t.commit("ws");
    let sub = ws.join("sub");
    let sub = sub.to_str().unwrap();
    let (n, text) = untimed(&t, "s1", &["--ws", sub], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "{text}");
    let (n, text) = untimed(&t, "s2", &["--ws", sub], &c1, &c2, "A", &[]);
    assert_eq!(n, 0, "precondition: cached for the sub-workspace: {text}");
    std::fs::write(ws.join(".alpackages/y.app"), "y").unwrap();
    let (n, text) = untimed(&t, "s3", &["--ws", sub], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "an ancestor's .app: {text}");
    let (n, text) = untimed(&t, "s4", &["--ws", sub], &c1, &c2, "A", &[]);
    assert_eq!(n, 0, "precondition: cached again: {text}");
    // Outside the sub-workspace's tree: only the package part of the key sees its bytes.
    std::fs::write(ws.join(".alpackages/y.app"), "z").unwrap();
    let (n, text) = untimed(&t, "s5", &["--ws", sub], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "an ancestor's .app's bytes: {text}");

    // An --out inside the workspace (the engine reads there): never a key.
    let inside = ws.join("out-in");
    let inside = inside.to_str().unwrap();
    for _ in 0..2 {
        t.clear_log();
        let (code, text) = t.run_on("aarch64", "repo", &["--out", inside, &c1, &c2], &[]);
        assert_eq!(code, Some(0), "{text}");
        assert!(text.contains("--out is inside the workspace"), "{text}");
        assert!(!text.contains("cached from"), "{text}");
    }
    std::fs::remove_dir_all(ws.join("out-in")).unwrap();

    // A package folder made and removed during the base (an ancestor's, outside the walked
    // tree): its parent's write stamp voids the run.
    std::fs::create_dir_all(ws.join("sub/deep")).unwrap();
    std::fs::write(ws.join("sub/deep/d.txt"), "d\n").unwrap();
    t.commit("ws");
    let deep = ws.join("sub/deep");
    let deep = deep.to_str().unwrap();
    std::fs::write(t.path("fix/A/transient-pkg"), "").unwrap();
    let o = t.out("tp");
    let (code, text) = t.run_on(
        "aarch64",
        "repo",
        &["--out", &o, "--ws", deep, "--fresh-base", &c1, &c2],
        &[],
    );
    std::fs::remove_file(t.path("fix/A/transient-pkg")).unwrap();
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(text.contains("sub was written"), "{text}");

    // Source dependencies (trees outside the workspace): never a key.
    std::fs::write(ws.join("al-sem.dependencies.json"), "[]").unwrap();
    for o in ["sd1", "sd2"] {
        let (n, text) = untimed(&t, o, &[], &c1, &c2, "A", &[]);
        assert_eq!(n, 4, "source dependencies: {text}");
        assert!(text.contains("source dependencies"), "{text}");
    }
}

/// ⟨TLS-387⟩ Only a base whose key did not move is kept (a workspace that moves during the
/// base's commands keeps nothing); a cached entry whose file changed is dropped and the base
/// measured again; the BASE takes a build of the same build inputs (TLS-379), a revision
/// head never does.
///
/// Proofs: /work/.al-sem/tools-notes/tls387/proofs.md.
#[cfg(target_os = "linux")]
#[test]
fn before_after_keeps_only_a_settled_base_and_checks_what_it_reuses() {
    let t = Ba::new();
    let (c1, c2) = (t.c1.clone(), t.c2.clone());
    // The workspace moves during the base (aldump edits it): VOID, and nothing kept.
    std::fs::write(t.path("fix/A/edit-ws"), "").unwrap();
    let o = t.out("moved");
    let (code, text) = t.run_on("aarch64", "repo", &["--out", &o, &c1, &c2], &[]);
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(text.contains("its outputs are not kept"), "{text}");
    assert_eq!(base_entries(&t), Vec::<String>::new(), "{text}");
    std::fs::remove_file(t.path("fix/A/edit-ws")).unwrap();
    t.git("ws", &["checkout", "-q", "--", "a.txt"]);

    // A changed file in an entry: dropped, measured again.
    let (n, text) = untimed(&t, "a", &[], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "{text}");
    let entry = t.path(&format!("cache/ba-base/{}", base_entries(&t)[0]));
    std::fs::write(entry.join("analyze-primary.json"), "{}").unwrap();
    let (n, text) = untimed(&t, "b", &[], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "a changed cached file is not reused: {text}");
    assert!(
        text.contains("has a missing or changed analyze-primary.json"),
        "{text}"
    );
    let (n, text) = untimed(&t, "c", &[], &c1, &c2, "A", &[]);
    assert_eq!(n, 0, "the fresh outputs were kept: {text}");

    // A package git does not see moves during a run that reused its base (the head's aldump
    // edits it): the key read at the end voids the run.
    std::fs::write(t.path("ws/.gitignore"), ".alpackages/\n").unwrap();
    t.commit("ws");
    std::fs::create_dir_all(t.path("ws/.alpackages")).unwrap();
    std::fs::write(t.path("ws/.alpackages/x.app"), "1").unwrap();
    let (n, text) = untimed(&t, "p1", &[], &c1, &c2, "A", &[]);
    assert_eq!(n, 4, "{text}");
    std::fs::write(t.path("fix/B/edit-pkg"), "").unwrap();
    t.clear_log();
    let o = t.out("p2");
    let (code, text) = t.run_on("aarch64", "repo", &["--out", &o, &c1, &c2], &[]);
    std::fs::remove_file(t.path("fix/B/edit-pkg")).unwrap();
    assert!(text.contains("cached from"), "precondition: reused: {text}");
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(text.contains("an input the engine reads moved"), "{text}");

    // A config file that appears during the run (the head's aldump writes it): the stamps
    // read at the end name a file the first read did not have.
    std::fs::write(t.path("fix/B/add-config"), "").unwrap();
    let o = t.out("q1");
    let (code, text) = t.run_on(
        "aarch64",
        "repo",
        &["--out", &o, "--fresh-base", &c1, &c2],
        &[],
    );
    std::fs::remove_file(t.path("fix/B/add-config")).unwrap();
    std::fs::remove_file(t.path("home/.al-sem/config.json")).unwrap();
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(text.contains("config.json was written"), "{text}");
    assert!(!text.contains("outputs kept"), "{text}");

    // The base's aldump rewritten during the run (no stamp covers a binary): only the key
    // read at the end sees it.
    std::fs::write(t.path("fix/A/edit-self"), "").unwrap();
    let o = t.out("b1");
    let (code, text) = t.run_on(
        "aarch64",
        "repo",
        &["--out", &o, "--fresh-base", &c1, &c2],
        &[],
    );
    std::fs::remove_file(t.path("fix/A/edit-self")).unwrap();
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(text.contains("another input"), "{text}");
    assert!(!text.contains("outputs kept"), "{text}");

    // A package git does not see written during the base and left with the same bytes (the
    // base's aldump touches it): the key is the same at the end, its write stamp is not.
    std::fs::write(t.path("fix/A/touch-pkg"), "").unwrap();
    let o = t.out("w1");
    let (code, text) = t.run_on(
        "aarch64",
        "repo",
        &["--out", &o, "--fresh-base", &c1, &c2],
        &[],
    );
    std::fs::remove_file(t.path("fix/A/touch-pkg")).unwrap();
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(
        !text.contains("outputs kept"),
        "a written input's base was kept: {text}"
    );

    // A VOID run keeps nothing, even when every input is back where it was at its end (the
    // base edits a.txt, the head checks it out again).
    std::fs::write(t.path("fix/A/edit-ws"), "").unwrap();
    std::fs::write(t.path("fix/B/restore-ws"), "").unwrap();
    let o = t.out("v1");
    let (code, text) = t.run_on(
        "aarch64",
        "repo",
        &["--out", &o, "--fresh-base", &c1, &c2],
        &[],
    );
    std::fs::remove_file(t.path("fix/A/edit-ws")).unwrap();
    std::fs::remove_file(t.path("fix/B/restore-ws")).unwrap();
    assert_eq!(code, Some(1), "VOID: {text}");
    assert!(
        !text.contains("outputs kept"),
        "a VOID run's base was kept: {text}"
    );

    // A tooling-only child of c1 as the BASE takes c1's build (nothing built for it).
    t.git("repo", &["checkout", "-q", &c1]);
    std::fs::create_dir_all(t.path("repo/.github")).unwrap();
    std::fs::write(t.path("repo/.github/n.md"), "n\n").unwrap();
    let c1t = t.commit("repo");
    let (_, text) = untimed(&t, "d", &[], &c1t, &c2, "A", &[]);
    assert!(
        !t.log().lines().any(|l| l.starts_with("cargo build")),
        "the base built: {text}"
    );
    let rep = t.report("d");
    assert_eq!(rep["base_binary_from"]["alsem"], json!(c1), "{text}");
    assert!(
        t.read("d/report.md")
            .contains(&format!("alsem from {}'s build", &c1[..10])),
        "{text}"
    );
    // The same commit as a revision HEAD builds (it never takes another commit's build).
    let (_, text) = untimed(&t, "e", &[], &c2, &c1t, "B", &[]);
    assert!(
        t.log().lines().any(|l| l.starts_with("cargo build")),
        "a head took another commit's build: {text}"
    );
}
