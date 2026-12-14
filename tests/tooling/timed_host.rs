//! ⟨TLS-323⟩ Timed runs off x86-64: which machine may time (`cdo-speed --timed-host`),
//! and cdo-speed holding the laptop's gate still from before its first timed call until
//! its servers are closed.
//!
//! The scripts are copies in a scratch repo whose own `master` carries the entry, `uname -m`
//! says aarch64, the servers and the clocks are `gate_scripts`' stubs, and `ssh` is a stub
//! that runs `$STUB_SSH` (what gate-cmd would do) and logs each call to `ssh-calls`.
//! Nothing here reaches a real gate, the real slot or the machine's power files.
//!
//! Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls323/proofs.md.

use crate::gate_scripts::{copy_gate_scripts, speed_with_stub_of, stub_perf};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// An environment variable and its value.
type Var<'a> = (&'a str, &'a str);

/// gate-cmd's `hold` that is granted and ends well.
const HELD: &str = "echo 'gate-cmd: held'; cat >/dev/null";

/// A granted hold that then waits until the first timed call has ended.
const MID: &str = "echo 'gate-cmd: held'
until grep -qhs '^[1-9]' \"$STUB_DIR\"/cpuns.*; do sleep 0.05; done
";

/// A granted hold that then waits until a round's call has ended (a server's 8th: the last
/// timed block runs, five more calls on that server to come).
const IN_ROUND: &str = "echo 'gate-cmd: held'
until grep -qhsE '^([89]|[1-9][0-9])[0-9]{9}$' \"$STUB_DIR\"/instr.*; do sleep 0.05; done
";

/// After a hold: each server still running once it is let go, into `bad`.
const LATE: &str = "cat >/dev/null
for f in /proc/[0-9]*/cmdline; do
    tr '\\0' ' ' <\"$f\" 2>/dev/null | grep -q \"^python3 ${LAPTOP}alsem\" && echo \"late $f\" >> \"$LAPTOP/bad\"
done
true";

/// This process's CPUs as the kernel lists them (an entry's `cpus`).
pub(crate) fn my_cpus() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|l| l.starts_with("Cpus_allowed_list:"))
        .unwrap();
    line.split_whitespace().nth(1).unwrap().to_owned()
}

/// The entry of `host:test`: 1 GB free, two build jobs.
pub(crate) fn entry(state: &str, decision: &str) -> String {
    format!(
        r#"{{"machine": "host:test", "state": "{state}", "floor_gb": 1, "jobs": 2, "cpus": "{}", "decision": "{decision}"}}"#,
        my_cpus()
    )
}

/// ⟨TLS-330⟩ The one coord question the tests of the owner's yes use.
pub(crate) const OWNER_YES: &str = "--owner-yes=q-20261213T100000-0123abcd";

/// That question, asked about `reasons` for taking master from `base` to `tree` and answered
/// with a yes, as `kraken coord question` prints it.
pub(crate) fn owner_said_yes(reasons: &str, base: &str, tree: &str) -> serde_json::Value {
    let what = match reasons {
        "speed" => "product code whose SPEED WAS NEVER MEASURED",
        "profile" => "a changed build profile of what we ship",
        "entry" => "a changed list of the machines that may time speed",
        _ => {
            "product code whose SPEED WAS NEVER MEASURED, with a changed build profile of what we ship"
        }
    };
    serde_json::json!({
        "id": &OWNER_YES["--owner-yes=".len()..],
        "to": "owner",
        "target": format!("{reasons} {base}..{tree}"),
        "text": format!(
            "al-sem: may this go to master once: {what} (tree {} on master {})? Why: a test.",
            &tree[..8],
            &base[..8]
        ),
        "answer": "Owner: yes\n",
    })
}

/// A stub `kraken` in `bin` whose coord folder is /coord and holds that one question, and the
/// file kraken's host side writes for a yes to it (`own_owner_yes_folder`).
pub(crate) fn coord_has(bin: &Path, question: &serde_json::Value) {
    let id = &OWNER_YES["--owner-yes=".len()..];
    let confirmed = bin.join("owner-yes");
    std::fs::create_dir_all(&confirmed).unwrap();
    let target = question["target"].as_str().unwrap_or_default();
    std::fs::write(confirmed.join(id), format!("{target}\n")).unwrap();
    std::fs::write(bin.join("question.json"), question.to_string()).unwrap();
    let stub = bin.join("kraken");
    let text = format!(
        "#!/bin/sh\n[ \"$CG_COORD_ROOT $*\" = '/coord coord question {id}' ] || exit 1\n\
         exec cat \"${{0%/*}}/question.json\"\n"
    );
    std::fs::write(&stub, text).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Laptop {
    dir: tempfile::TempDir,
    repo: PathBuf,
}

impl Drop for Laptop {
    fn drop(&mut self) {
        crate::cdo_slot::teardown_slot(&self.dir.path().join("slot"));
    }
}

impl Laptop {
    /// A laptop approved for timed runs.
    fn new() -> Laptop {
        Laptop::with(&format!("[{}]", entry("open", "q-1")))
    }

    /// `json`: the entries in master's scripts/timed-hosts.
    fn with(json: &str) -> Laptop {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        copy_gate_scripts(&repo);
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/remote-gate");
        std::fs::copy(from, repo.join("scripts/remote-gate")).unwrap();
        std::fs::write(
            repo.join("scripts/timed-hosts"),
            format!("# a line\n{json}\n"),
        )
        .unwrap();
        crate::git::run(&repo, &["init", "-q", "-b", "master"]);
        crate::git::run(&repo, &["add", "-A"]);
        crate::git::run(&repo, &["commit", "-qm", "base"]);
        let l = Laptop { dir, repo };
        l.put("cgroup/memory.max", "17179869184");
        l.put("cgroup/memory.events", "oom 0\noom_kill 3");
        l.put("cgroup/memory.stat", "anon 1048576\nshmem 0\nkernel 0");
        l.put("meminfo", "MemAvailable: 8388608 kB");
        l.put("power/ucsi-source-psy-a/online", "0");
        l.put("power/ucsi-source-psy-b/online", "1");
        l.put("power/qcom-battmgr-ac/online", "0");
        l.put("bin/ssh", "#!/bin/bash\necho \"$*\" >> \"$STUB_DIR/ssh-calls\"\neval \"$STUB_SSH\"\necho end >> \"$STUB_DIR/ssh-calls\"");
        let ssh = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(l.path("bin/ssh"), ssh).unwrap();
        l
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("{text}\n")).unwrap();
    }

    /// The environment every run here has, `ssh` as gate-cmd's answer.
    fn env(&self, ssh: &str) -> Vec<(String, String)> {
        let host_path = std::env::var("PATH").unwrap();
        let file = |rel: &str| self.path(rel).display().to_string();
        [
            ("KRAKEN_TARGET", "host:test".to_owned()),
            ("CDO_GATE_CGROUP", file("cgroup")),
            ("CDO_GATE_MEMINFO", file("meminfo")),
            ("CDO_SPEED_POWER_DIR", file("power")),
            // Counts on every call (a run here needs them), both stub PMUs, and round calls
            // long enough for the round total to be judged.
            ("CDO_SPEED_INSTR", String::new()),
            ("CDO_SPEED_PERF", stub_perf(&self.path("bin"))),
            ("STUB_PERF_SPLIT", "0.3".to_owned()),
            ("STUB_ROUND_BURN_S", "0.4".to_owned()),
            ("CDO_SLOT_TIMED_GRACE_S", "0".to_owned()),
            ("LAPTOP", file("")),
            ("STUB_SSH", ssh.to_owned()),
            ("PATH", format!("{}:{host_path}", file("bin"))),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .to_vec()
    }

    /// One cdo-speed run on the laptop: (exit, stdout + stderr).
    fn speed(&self, ssh: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
        self.speed_by(&self.repo.join("scripts/cdo-speed"), "aarch64", ssh, env)
    }

    fn speed_by(
        &self,
        script: &Path,
        machine: &str,
        ssh: &str,
        env: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        self.speed_with(script, machine, &[], ssh, env)
    }

    /// With more arguments, which name the run's state folder: `state-<args joined by ->`.
    fn speed_with(
        &self,
        script: &Path,
        machine: &str,
        args: &[&str],
        ssh: &str,
        env: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let mine = self.env(ssh);
        let mut all: Vec<(&str, &str)> =
            mine.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        all.extend(env);
        speed_with_stub_of(
            self.dir.path(),
            script,
            machine,
            "0.5 0.5 0.5 1/100 1",
            args,
            &all,
        )
    }

    /// `python3 scripts/cdo-speed --timed-host`.
    fn timed_host(&self, machine: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
        let mut cmd = crate::clean_env::command("python3");
        cmd.arg(self.repo.join("scripts/cdo-speed"))
            .arg("--timed-host")
            .env("KRAKEN_TARGET", "host:test");
        for (k, v) in env {
            cmd.env(k, v);
        }
        said(crate::on_host(&mut cmd, machine))
    }

    /// `bash scripts/cdo-slot <args>` on the laptop, with its private slot.
    fn slot(&self, args: &[&str]) -> (Option<i32>, String) {
        let mut cmd = crate::clean_env::command("bash");
        crate::cdo_slot::owned(&mut cmd)
            .arg(self.repo.join("scripts/cdo-slot"))
            .args(args)
            .env("CDO_SLOT_DIR", self.path("slot"))
            .env("CDO_SLOT_POLL_S", "1")
            .env("CDO_SLOT_TOKEN", "tok")
            .envs(self.env(""));
        said(crate::on_host(&mut cmd, "aarch64"))
    }

    fn state(&self, rel: &str) -> PathBuf {
        self.path("state-").join(rel)
    }

    /// The ssh stub's log: each call's arguments, `end` for one that ended by itself.
    fn ssh_calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.state("ssh-calls")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// Whether any stub server ever started (a timed call may have begun).
    fn served(&self) -> bool {
        self.state("live").exists()
    }

    fn verdict(&self) -> String {
        let v = self.json("state-/out/speed.json");
        v["verdict"].as_str().unwrap_or("none").to_owned()
    }

    /// A JSON file, or null.
    fn json(&self, rel: &str) -> serde_json::Value {
        let text = std::fs::read_to_string(self.path(rel)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// `scripts/cdo-gate <args>`, with a grammar clone at `grammar`.
    fn gate_says(&self, machine: &str, args: &[&str]) -> (Option<i32>, String) {
        let host_path = std::env::var("PATH").unwrap();
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(self.repo.join("scripts/cdo-gate"))
            .args(args)
            .current_dir(&self.repo)
            .env("TREE_SITTER_AL_PATH", self.path("grammar"))
            .env(
                "PATH",
                format!("{}:{host_path}", self.path("bin").display()),
            )
            .env("KRAKEN_TARGET", "host:test");
        said(crate::on_host(&mut cmd, machine))
    }

    /// The grammar clone, with one commit, which ⟨TLS-357⟩ a new commit of the repo names
    /// (stamp and sidecar); the proof's grammar: `<base's>/<head's>`, both that commit.
    fn grammar(&self) -> String {
        let grammar = self.path("grammar");
        std::fs::create_dir_all(&grammar).unwrap();
        crate::git::run(&grammar, &["init", "-q", "-b", "main"]);
        let g = crate::grammar_commit(&grammar, "g", "g");
        crate::stamp_grammar(&self.repo, &g, "g");
        self.commit(&[]);
        format!("{g}/{g}")
    }

    fn rev(&self, what: &str) -> String {
        let out = crate::git::run(&self.repo, &["rev-parse", what]).stdout;
        String::from_utf8(out).unwrap().trim().to_owned()
    }

    /// A commit of the repo with `files` changed; its id.
    fn commit(&self, files: &[(&str, &str)]) -> String {
        for (rel, text) in files {
            self.put(&format!("repo/{rel}"), text);
        }
        crate::git::run(&self.repo, &["add", "-A"]);
        crate::git::run(&self.repo, &["commit", "-qm", "c"]);
        self.rev("HEAD")
    }
}

/// cdo-speed's own last line (the stub reaper writes after it).
fn last_line(text: &str) -> &str {
    let mine = |l: &&str| l.starts_with("cdo-speed: ");
    text.lines().rfind(mine).unwrap_or_default()
}

fn said(cmd: &mut std::process::Command) -> (Option<i32>, String) {
    let out = cmd.output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code(), text)
}

/// Which machine may time: x86-64 without reading anything; elsewhere only one whole,
/// unique entry for this machine's name and CPUs in MASTER's file. Any doubt is a no
/// (neither 0 nor 3), and a branch can't approve itself.
#[test]
fn timed_host_needs_a_whole_entry_on_master() {
    let open = entry("open", "q-1");
    let mut bad = Vec::new();
    let mut no = |json: &str, env: &[(&str, &str)], why: &str| {
        let (code, text) = Laptop::with(json).timed_host("aarch64", env);
        if code != Some(1) || !text.contains(why) {
            bad.push(format!("{json} {env:?}: {code:?}, not \"{why}\": {text}"));
        }
    };
    let whole = format!("[{open}]");
    no("[]", &[], "host:test has no entries");
    no(&whole, &[("KRAKEN_TARGET", "")], "KRAKEN_TARGET is not set");
    no(
        &whole,
        &[("KRAKEN_TARGET", "host:other")],
        "host:other has no entries",
    );
    no(&format!("[{open}, {open}]"), &[], "host:test has 2 entries");
    let changed = |from: &str, to: &str| {
        let json = whole.replace(from, to);
        assert_ne!(json, whole, "{from} is not in {whole}");
        json
    };
    for (from, to, why) in [
        (r#""jobs": 2, "#, "", "an entry needs exactly"),
        (
            r#""jobs": 2, "#,
            r#""jobs": 2, "note": "x", "#,
            "an entry needs exactly",
        ),
        (
            r#""jobs": 2, "#,
            r#""jobs": 2, "jobs": 2, "#,
            "a field given twice",
        ),
        (
            r#""jobs": 2, "#,
            r#""jobs": "2", "#,
            "an entry needs exactly",
        ),
        (r#""jobs": 2, "#, r#""jobs": 0, "#, "at least 1"),
        (r#""open""#, r#""Open""#, "state is trial or open"),
        (r#""q-1""#, r#"" ""#, "needs the owner's decision"),
        (
            r#""cpus": ""#,
            r#""cpus": "77,"#,
            "this process may use CPUs",
        ),
        ("[{", "{", "can't be read or used"),
    ] {
        no(&changed(from, to), &[], why);
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));

    // The entry on a branch and in the working tree only.
    let l = Laptop::with("[]");
    crate::git::run(&l.repo, &["checkout", "-qb", "mine"]);
    std::fs::write(l.repo.join("scripts/timed-hosts"), &whole).unwrap();
    crate::git::run(&l.repo, &["commit", "-qam", "approve myself"]);
    let (code, text) = l.timed_host("aarch64", &[]);
    assert_eq!(code, Some(1), "a branch approved itself: {text}");

    assert_eq!(Laptop::new().timed_host("aarch64", &[]).0, Some(0));
    let trial = Laptop::with(&format!("[{}]", entry("trial", "")));
    assert_eq!(trial.timed_host("aarch64", &[]).0, Some(3));
    let (code, text) = trial.speed(HELD, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("host:test is in trial") && trial.ssh_calls().is_empty(),
        "{text}"
    );

    // No stand-in is a real run's: each test hook alone stops it, not only those this
    // laptop's rules read. (No such workspace: a run that went on would stop there.)
    let open = Laptop::new();
    for hook in [
        "CDO_SPEED_POWER_DIR",
        "CDO_GATE_CGROUP",
        "CDO_GATE_MEMINFO",
        "CDO_SPEED_PERF",
        "CDO_HOST_SUSPENDED_FILE",
    ] {
        let mut cmd = crate::clean_env::command("python3");
        cmd.arg(open.repo.join("scripts/cdo-speed"))
            .arg("/nonexistent");
        for k in ["CDO_SLEEP_LOG", "CDO_SPEED_THERMAL_DIR", "CDO_GATE_CGROUP"] {
            cmd.env_remove(k);
        }
        cmd.env("KRAKEN_TARGET", "host:test")
            .env("CDO_SLOT_TEST_KEEPER_OWNER", "")
            .env(hook, "x");
        let (code, text) = said(crate::on_host(&mut cmd, "aarch64"));
        assert_eq!(code, Some(2), "{hook}: {text}");
        assert!(text.contains(&format!("{hook} is a test hook")), "{text}");
    }

    // x86-64: yes, and git is never asked.
    l.put(
        "bin/git",
        "#!/bin/sh\necho asked >> \"$LAPTOP/git-calls\"\nexit 1",
    );
    let exe = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(l.path("bin/git"), exe).unwrap();
    let env = l.env("");
    let env: Vec<_> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let (code, text) = l.timed_host("x86_64", &env);
    assert_eq!((code, text.as_str()), (Some(0), ""));
    assert!(!l.path("git-calls").exists(), "x86-64 read the entry");
}

/// On x86-64 a whole run asks neither the laptop's gate nor its files, whatever the
/// environment names.
#[test]
fn x86_runs_never_ask_the_laptops_gate() {
    let l = Laptop::new();
    l.put("cgroup/memory.events", "garbage");
    l.put("power/ucsi-source-psy-b/online", "0");
    let script = l.repo.join("scripts/cdo-speed");
    // Nor does a bad value of its test hooks matter here.
    let bad = [
        ("CDO_SPEED_GATE_START_S", "x"),
        ("CDO_SPEED_GATE_END_S", "x"),
    ];
    let (code, text) = l.speed_by(&script, "x86_64", "exit 64", &bad);
    assert_eq!(code, Some(0), "{text}");
    assert!(l.ssh_calls().is_empty(), "{text}");
}

/// The slot lets only the caller that holds the gate time, on an approved machine: without
/// the option, or under `run`, no; without an entry, no. The ids it writes name exactly its
/// hold and its timing, and `probe --ids` sees them end while another timing of the same
/// token runs. A start that would only share a running timing gets no ids.
#[test]
fn laptop_slot_times_only_for_a_caller_holding_the_gate() {
    let me = std::process::id().to_string();
    let l = Laptop::new();
    let ids = l.path("ids").display().to_string();
    let flag = "--caller-will-hold-gate";
    let (code, text) = l.slot(&["run", "a", "b", "--timed", flag, &ids, "--", "true"]);
    assert_eq!(code, Some(2), "{text}");
    let acquire = ["acquire", "a", "b", "--bind", &me, "--timed", flag, &ids];
    let (code, text) = l.slot(&acquire[..6]);
    assert_eq!(code, Some(6), "{text}");

    let none = Laptop::with("[]");
    let (code, text) = none.slot(&acquire);
    assert_eq!(code, Some(6), "{text}");
    assert!(text.contains("host:test has no entries"), "{text}");

    let (code, text) = l.slot(&acquire);
    assert_eq!(code, Some(0), "{text}");
    let first = std::fs::read_to_string(&ids).unwrap();
    let probe = |ids: &str| {
        let mut args = vec!["probe", "--ids"];
        args.extend(ids.split_whitespace());
        l.slot(&args)
    };
    assert_eq!(probe(&first), (Some(0), String::new()));

    std::fs::remove_file(&ids).unwrap();
    let (code, text) = l.slot(&acquire);
    assert_eq!(code, Some(4), "{text}");
    assert!(
        !Path::new(&ids).exists(),
        "a shared timing gave ids: {text}"
    );
    // cdo-speed beside a running timing of its own token times nothing.
    let (code, text) = l.speed(HELD, &[("CDO_SLOT_TOKEN", "tok")]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("nothing taken"), "{text}");
    assert!(l.ssh_calls().is_empty() && !l.served(), "{text}");

    // The timing's keeper ends, and the same token starts another timing.
    let tid = first.split_whitespace().nth(1).unwrap();
    kill_holder(&l.path(&format!("slot/id/timed.{tid}")));
    let (code, text) = l.slot(&acquire);
    assert_eq!(code, Some(4), "{text}");
    let second = std::fs::read_to_string(&ids).unwrap();
    assert_eq!(probe(&second).0, Some(0));
    assert_eq!(probe(&first), (Some(1), "its timing ended\n".to_owned()));
    let mut mixed: Vec<&str> = second.split_whitespace().collect();
    mixed[2] = "0123456789abcdef";
    assert_eq!(probe(&mixed.join(" ")).0, Some(1), "no commit mark");
    assert_eq!(probe("a b c").0, Some(2));
}

/// cdo-slot says "already timed" (4) and writes no ids: cdo-speed has no timing of its own
/// to check at the end, so it times nothing and never asks the gate.
#[test]
fn laptop_run_needs_the_ids_of_its_own_timing() {
    let l = Laptop::new();
    let slot = l.repo.join("scripts/cdo-slot");
    std::fs::rename(&slot, l.repo.join("scripts/cdo-slot.real")).unwrap();
    let stub = "#!/bin/bash\n[ \"$1\" != acquire ] || exit 4\nexec bash \"$0.real\" \"$@\"\n";
    std::fs::write(&slot, stub).unwrap();
    let (code, text) = l.speed(HELD, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("gave this run no timing of its own"),
        "{text}"
    );
    assert!(l.ssh_calls().is_empty() && !l.served(), "{text}");
}

/// Kill whoever has the lock file `f` open, and wait until nobody has.
fn kill_holder(f: &Path) {
    let f = f.canonicalize().unwrap();
    crate::gate_scripts::until(30, "the lock's holders end", || {
        let mut found = false;
        for p in std::fs::read_dir("/proc").unwrap().flatten() {
            let Some(pid) = p.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else {
                continue;
            };
            let fds = std::fs::read_dir(p.path().join("fd"));
            if fds.is_ok_and(|fds| {
                fds.flatten()
                    .any(|e| std::fs::read_link(e.path()).is_ok_and(|t| t == f))
            }) {
                found = true;
                // SAFETY: a process of this test's own slot folder.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        !found
    });
}

/// A whole run: the gate is asked once, at the laptop's own address with its pinned key,
/// held before the first server starts, and let go when the servers are gone. Only this
/// process has the pipe's writing end, so its death alone ends the hold.
#[test]
fn laptop_run_holds_its_gate_from_first_to_last_call() {
    let l = Laptop::new();
    // gate-cmd's side: is a server alive as it says `held`, and once stdin closed; who has
    // the writing end of our stdin while the servers run. (One `find`: a process per open file
    // took seconds on a busy host, longer than the run.)
    let ssh = format!(
        r#"ls "$STUB_DIR"/cpuns.* >/dev/null 2>&1 && echo early >> "$LAPTOP/bad"
{MID}pipe=$(readlink /proc/$$/fd/0); pipe=${{pipe//[!0-9]/}}
for f in $(find /proc/[0-9]*/fd -lname "pipe:\[$pipe\]" 2>/dev/null); do
    p=${{f#/proc/}}; p=${{p%%/*}}
    grep -qs '^flags:.*1$' "/proc/$p/fdinfo/${{f##*/}}" && tr '\0' ' ' </proc/$p/cmdline >> "$LAPTOP/writers" && echo >> "$LAPTOP/writers"
done
cat >/dev/null
for f in "$STUB_DIR"/live/[0-9]*; do
    [ -e "$f" ] && kill -0 "${{f##*/}}" 2>/dev/null && echo "late ${{f##*/}}" >> "$LAPTOP/bad"
done
true"#
    );
    let (code, text) = l.speed(&ssh, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(l.verdict(), "PASS", "{text}");
    let calls = l.ssh_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls[0].contains("StrictHostKeyChecking=yes")
            && calls[0].contains(" gate@192.168.2.164 hold 11"),
        "{calls:?}"
    );
    assert_eq!(calls[1], "end");
    let bad = std::fs::read_to_string(l.path("bad")).unwrap_or_default();
    assert_eq!(bad, "", "{text}");
    let writers = std::fs::read_to_string(l.path("writers")).unwrap();
    assert_eq!(writers.lines().count(), 1, "{writers}");
    assert!(writers.contains("/scripts/cdo-speed "), "{writers}");
}

/// Any answer but the exact line `gate-cmd: held` starts nothing: exit 2, no server. Only
/// ssh's 255 tries the other address, and never after `held`.
#[test]
fn laptop_run_starts_nothing_without_the_exact_held() {
    let silent = [("CDO_SPEED_GATE_START_S", "31.5")];
    let cases: [(&str, &[Var], usize, &str); 9] = [
        (
            HELD,
            &[("CDO_SPEED_GATE_START_S", "x")],
            0,
            "a wait for the laptop's gate is no number",
        ),
        (
            "echo 'gate-cmd: held now'; cat >/dev/null",
            &silent,
            1,
            "did not answer within 31.5 s",
        ),
        ("printf 'gate-cmd: held'", &[], 1, "(exit 0)"),
        ("echo 'gate-cmd: refused: x'; exit 64", &[], 1, "(exit 64)"),
        ("echo 'gate-cmd: busy'; exit 75", &[], 1, "(exit 75)"),
        ("exit 255", &[], 2, "at either address"),
        ("cat >/dev/null", &silent, 1, "did not answer within 31.5 s"),
        (
            "exit 255",
            &[("CDO_SPEED_GATE_START_S", "30")],
            0,
            "not held within 30 s",
        ),
        (
            "echo 'gate-cmd: held'; exit 255",
            &[],
            1,
            "had ended (exit 255)",
        ),
    ];
    std::thread::scope(|s| {
        for (ssh, env, calls, why) in cases {
            s.spawn(move || {
                let l = Laptop::new();
                let (code, text) = l.speed(ssh, env);
                assert_eq!(code, Some(2), "{ssh}: {text}");
                assert!(text.contains(why), "{ssh}: {text}");
                assert!(!l.served(), "{ssh}: a server started: {text}");
                let asked = l.ssh_calls().iter().filter(|c| *c != "end").count();
                assert_eq!(asked, calls, "{ssh}: {text}");
            });
        }
        s.spawn(|| {
            let l = Laptop::new();
            let ssh = format!(r#"case "$*" in *@192.*) exit 255 ;; esac; {HELD}"#);
            let (code, text) = l.speed(&ssh, &[]);
            assert_eq!(code, Some(0), "the second address: {text}");
            assert!(l.ssh_calls()[1].contains("@172.17.0.1 hold 1"), "{text}");
        });
    });
}

/// The laptop's own state before the first call: no mains power, no memory limit or count
/// of memory kills, no suspend clock: exit 2, nothing timed, and a hold that was granted is
/// let go.
#[test]
fn laptop_run_needs_power_memory_and_clock_readings() {
    let full = "anon 16106127361\nshmem 0\nkernel 0";
    let cases: [(&str, &str, &str); 10] = [
        ("cgroup/memory.stat", full, "less than 1 GB is free"),
        ("cgroup/memory.stat", "", "less than 1 GB is free"),
        ("meminfo", "MemAvailable: 9 kB", "less than 1 GB is free"),
        ("power/ucsi-source-psy-b/online", "0", "no mains power"),
        ("power/ucsi-source-psy-b/online", "", "no mains power"),
        ("cgroup/memory.max", "max", "no memory limit"),
        ("cgroup/memory.max", "", "no memory limit"),
        ("cgroup/memory.events", "oom 0", "no count of memory kills"),
        ("suspended", "x", "the suspend clock can't be read"),
        ("power", "", "no mains power"),
    ];
    std::thread::scope(|s| {
        for (file, text, why) in cases {
            s.spawn(move || {
                let l = Laptop::new();
                l.put("suspended", "0");
                match text {
                    "" if file == "power" => std::fs::remove_dir_all(l.path(file)).unwrap(),
                    "" => std::fs::remove_file(l.path(file)).unwrap(),
                    _ => l.put(file, text),
                }
                let clock = l.path("suspended").display().to_string();
                let (code, said) = l.speed(HELD, &[("CDO_HOST_SUSPENDED_FILE", &clock)]);
                assert_eq!(code, Some(2), "{file} {text}: {said}");
                assert!(said.contains(why) && !l.served(), "{file} {text}: {said}");
                let calls = l.ssh_calls();
                if why == "no mains power" {
                    assert!(calls.is_empty(), "{file}: {calls:?}");
                } else {
                    assert_eq!(calls.last().unwrap(), "end", "{file}: {calls:?}");
                }
            });
        }
    });
}

/// After the first timed call a lost proof wins over any verdict: VOID (66) when the gate,
/// our own timing or mains power did not last, also when the hold ended with exit 0 in the
/// last block, or the power is back once the servers are closed; no verdict (2) when a process
/// was killed for memory or the host's sleep can't be read. speed.json says the same.
#[test]
fn laptop_run_has_no_verdict_when_a_proof_is_lost() {
    // Our timing's keeper killed, then a second timing of the same token and hold.
    let other_timing = format!(
        r#"{MID}for f in $(find /proc/[0-9]*/fd -lname "$CDO_SLOT_DIR/id/timed.*" 2>/dev/null); do
    p=${{f#/proc/}}; kill -9 "${{p%%/*}}"
done
bash "$LAPTOP/repo/scripts/cdo-slot" acquire x y --bind $$ --timed --caller-will-hold-gate "$LAPTOP/ids2" >&2
cat >/dev/null"#
    );
    let mid = |what: &str| format!("{MID}{what}\ncat >/dev/null");
    let cases = [
        (format!("{MID}exit 75"), 66, "held to the end (exit 75, "),
        (
            format!("{IN_ROUND}exit 0"),
            66,
            "held to the end (exit 0, before it was let go)",
        ),
        (format!("{HELD}; exit 75"), 66, "held to the end (exit 75)"),
        (
            format!(
                "{IN_ROUND}p=\"$LAPTOP/power/ucsi-source-psy-b/online\"
echo 0 > \"$p\"; cat >/dev/null; echo 1 > \"$p\""
            ),
            66,
            "after the last call",
        ),
        (format!("{HELD}; exec sleep 60"), 66, "(no exit in 3 s)"),
        (other_timing, 66, "its timing ended"),
        (
            mid("echo 0 > \"$LAPTOP/power/ucsi-source-psy-b/online\""),
            66,
            "no mains power seen",
        ),
        (
            mid("echo 'oom_kill 4' > \"$LAPTOP/cgroup/memory.events\""),
            2,
            "(3 -> 4)",
        ),
        (
            mid("echo 'oom_kill 2' > \"$LAPTOP/cgroup/memory.events\""),
            2,
            "(3 -> 2)",
        ),
        (mid("rm \"$LAPTOP/cgroup/memory.events\""), 2, "(3 -> None)"),
        (
            mid("echo x > \"$LAPTOP/suspended\""),
            2,
            "whether the host slept during the timing can't be read",
        ),
    ];
    std::thread::scope(|s| {
        for (ssh, exit, why) in &cases {
            s.spawn(move || {
                let l = Laptop::new();
                l.put("suspended", "0");
                let clock = l.path("suspended").display().to_string();
                let env = [
                    ("CDO_SPEED_GATE_END_S", "3"),
                    ("CDO_SLOT_TOKEN", "tok"),
                    ("CDO_HOST_SUSPENDED_FILE", clock.as_str()),
                ];
                let (code, text) = l.speed(ssh, &env);
                assert_eq!(code, Some(*exit), "{ssh}: {text}");
                assert!(text.contains(why), "{ssh}: {text}");
                assert!(!text.contains("cdo-speed: PASS"), "{ssh}: {text}");
                let want = if *exit == 66 { "VOID" } else { "CANNOT RUN" };
                assert_eq!(l.verdict(), want, "{ssh}: {text}");
                if ssh.contains("ids2") {
                    assert!(l.path("ids2").exists(), "no second timing: {text}");
                }
            });
        }
        // Power lost after the gate is held and before the first timed call: nothing was
        // timed, so the run stops there as one that never began.
        s.spawn(|| {
            let l = Laptop::new();
            let mains = l.path("power/ucsi-source-psy-b/online");
            let mains = mains.display().to_string();
            let (code, text) = l.speed(HELD, &[("STUB_UNPLUG", &mains)]);
            assert_eq!(code, Some(2), "{text}");
            let why = "before the first timed call: timed nothing";
            assert!(text.contains(why), "{text}");
            assert_eq!(l.verdict(), "REFUSED", "{text}");
        });
    });
}

/// `--trial` judges nothing, whatever happens: its result is another file, with `outcome`
/// and no `verdict`, an older result in the folder is gone, its last line says TRIAL and the
/// exit is 2. Beside it a line a second with each core's busy share and the memory. x86-64
/// has no trial.
#[test]
fn laptop_trial_judges_nothing() {
    let slower: &[Var] = &[("STUB_SECOND_FACTOR", "1.0"), ("STUB_CPI_HEAD", "1.5")];
    let cases: [(&str, &[Var], &str, &str); 5] = [
        (HELD, &[], "would be PASS", "PASS"),
        (HELD, slower, "would be FAIL", "FAIL"),
        (
            HELD,
            &[("STUB_FAIL_CALL_HEAD", "2")],
            "CANNOT RUN: call failed",
            "CANNOT RUN",
        ),
        (
            HELD,
            &[("STUB_INIT_FAIL_HEAD", "1")],
            "CANNOT RUN",
            "CANNOT RUN",
        ),
        ("exit 75", &[], "(exit 75)", "REFUSED"),
    ];
    std::thread::scope(|s| {
        for (ssh, env, why, outcome) in cases {
            s.spawn(move || {
                let l = Laptop::with(&format!("[{}]", entry("trial", "")));
                l.put("state---trial/out/speed.json", r#"{"verdict": "PASS"}"#);
                let script = l.repo.join("scripts/cdo-speed");
                let (code, text) = l.speed_with(&script, "aarch64", &["--trial"], ssh, env);
                assert_eq!(code, Some(2), "{outcome}: {text}");
                // After it only stderr, which starts with cdo-slot's "for a trial" line.
                let (said, err) = text.split_once("cdo-speed: for a trial by hand").unwrap();
                let last = last_line(said);
                assert!(
                    last.starts_with("cdo-speed: TRIAL (no verdict): ") && last.contains(why),
                    "{outcome}: {text}"
                );
                assert!(!err.contains("TRIAL"), "{outcome}: {text}");
                assert!(!l.path("state---trial/out/speed.json").exists(), "{text}");
                let json = l.json("state---trial/out/speed-trial.json");
                assert_eq!(json["outcome"], outcome, "{json}: {text}");
                assert!(json.get("verdict").is_none(), "{json}");
                if outcome == "PASS" {
                    let load = l.path("state---trial/out/speed-trial-load.jsonl");
                    let load = std::fs::read_to_string(load).unwrap();
                    let line: serde_json::Value =
                        serde_json::from_str(load.lines().next().unwrap()).unwrap();
                    assert!(!line["busy"].as_object().unwrap().is_empty(), "{line}");
                    assert_eq!(line["memory"]["anon"], 1048576, "{line}");
                }
            });
        }
    });

    let l = Laptop::new();
    let script = l.repo.join("scripts/cdo-speed");
    for (machine, extra, why) in [
        ("x86_64", "--rounds=1", "--trial is only for a machine"),
        ("aarch64", "--no-build", "--trial is one whole run by hand"),
    ] {
        let (code, text) = l.speed_with(&script, machine, &["--trial", extra], HELD, &[]);
        assert_eq!(code, Some(2), "{text}");
        assert!(text.contains(why), "{text}");
    }
}

/// Arguments that can't be run leave the older result in `--out` as it was, and a result has
/// the mode the umask asks for, on every machine.
#[test]
fn bad_arguments_keep_the_older_result_and_the_umask_counts() {
    let l = Laptop::new();
    let script = l.repo.join("scripts/cdo-speed");
    let cases: [(&[&str], &str); 4] = [
        (&["--trial", "--no-build"], "--trial is one whole run"),
        (&["--rounds=99"], "--rounds 99: give 1 to"),
        (&["--trial", "--rounds=99"], "--rounds 99: give 1 to"),
        (&["--no-build", "--head-exe="], "needs the --run-token"),
    ];
    for (args, why) in cases {
        let old = format!("state-{}/out/speed.json", args.join("-"));
        l.put(&old, r#"{"verdict": "PASS"}"#);
        // The stub clock needs both binaries: off, or it would stop the last case first.
        let env = [("CDO_SPEED_TEST_WALL_IS_CPU", "")];
        let (code, text) = l.speed_with(&script, "aarch64", args, HELD, &env);
        assert_eq!(code, Some(2), "{args:?}: {text}");
        assert!(text.contains(why), "{args:?}: {text}");
        assert_eq!(l.json(&old)["verdict"], "PASS", "{args:?}: {text}");
    }

    for (umask, mode) in [("077", 0o600), ("022", 0o644)] {
        let l = Laptop::new();
        l.put(
            "driver.py",
            &format!(
                "import os, runpy, sys
os.umask(0o{umask})
sys.argv = [os.environ['LAPTOP'] + '/repo/scripts/cdo-speed', *sys.argv[1:]]
runpy.run_path(sys.argv[0], run_name='__main__')"
            ),
        );
        let (code, text) = l.speed_by(&l.path("driver.py"), "x86_64", HELD, &[]);
        assert_eq!(code, Some(0), "{text}");
        let file = std::fs::metadata(l.state("out/speed.json")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, mode, "{umask}: {text}");
    }
}

/// Off x86-64 there is no heat rule to set and no run without counts: each such switch
/// stops the run before the gate is asked, and an older PASS in its folder is gone.
#[test]
fn laptop_run_refuses_the_switches_it_has_no_use_for() {
    let cases: [(&[&str], &[Var], &str); 6] = [
        (
            &[],
            &[("CDO_SPEED_COOL_C", "50")],
            "CDO_SPEED_COOL_C is not",
        ),
        (
            &[],
            &[("CDO_SPEED_COOL_WAIT_S", "1")],
            "CDO_SPEED_COOL_WAIT_S is not",
        ),
        (
            &[],
            &[("CDO_SPEED_HEAT_WATCH", "0")],
            "CDO_SPEED_HEAT_WATCH is not",
        ),
        (
            &["--aa-heat-watch", "on"],
            &[],
            "--aa-heat-watch is not for this host",
        ),
        (&[], &[("CDO_SPEED_INSTR", "0")], "CDO_SPEED_INSTR=0"),
        (
            &[],
            &[("CDO_SPEED_PERF", "/nonexistent")],
            "no instruction counts here",
        ),
    ];
    std::thread::scope(|s| {
        for (args, env, why) in cases {
            s.spawn(move || {
                let l = Laptop::new();
                let old = format!("state-{}/out/speed.json", args.join("-"));
                l.put(&old, r#"{"verdict": "PASS"}"#);
                let script = l.repo.join("scripts/cdo-speed");
                let (code, text) = l.speed_with(&script, "aarch64", args, HELD, env);
                assert_eq!(code, Some(2), "{why}: {text}");
                assert!(text.contains(why), "{why}: {text}");
                assert!(l.ssh_calls().is_empty() && !l.served(), "{why}: {text}");
                assert_ne!(l.json(&old)["verdict"], "PASS", "{why}: {text}");
            });
        }
    });
}

/// Off x86-64 seconds alone decide nothing: a judged row without whole counts, a run
/// without a judged model build, test universe or round total, and a row whose sides differ
/// in the clock AND in cycles per instruction end with no verdict (2). One of the two alone is judged as everywhere:
/// a slower clock passes on its instructions, more cycles at the same clock fail.
#[test]
fn laptop_run_needs_whole_counts_and_every_judged_row() {
    let one = ("STUB_SECOND_FACTOR", "1.0");
    // Both warm-up rows too short to be judged (each case names one of them).
    let short = [one, ("STUB_BUILD_S", "0.1")];
    let cases: [(&[Var], i32, &str); 7] = [
        (&short, 2, "build: not judged in this run, and it must be"),
        (
            &short,
            2,
            "warm-tests: not judged in this run, and it must be",
        ),
        (
            &[one, ("STUB_PARTIAL_CALL", "1")],
            2,
            "build: a count may be partial",
        ),
        (
            &[one, ("STUB_ROUND_BURN_S", "")],
            2,
            "round-total: not judged in this run, and it must be",
        ),
        (
            &[("STUB_SLOW_HEAD", "1.3")],
            2,
            "warm-tests: the sides differ in both clock",
        ),
        (&[one, ("STUB_SLOW_HEAD", "1.3")], 0, "cdo-speed: PASS"),
        (&[one, ("STUB_CPI_HEAD", "1.5")], 1, "FAIL: build: CPU time"),
    ];
    std::thread::scope(|s| {
        for (env, exit, why) in cases {
            s.spawn(move || {
                let l = Laptop::new();
                let (code, text) = l.speed(HELD, env);
                assert_eq!(code, Some(exit), "{env:?}: {text}");
                assert!(text.contains(why), "{env:?}: {text}");
                if exit == 2 {
                    assert_eq!(l.verdict(), "CANNOT RUN", "{env:?}: {text}");
                    assert!(!text.contains("cdo-speed: PASS"), "{env:?}: {text}");
                }
            });
        }
    });
    // The same on x86-64: judged as before.
    let l = Laptop::new();
    let script = l.repo.join("scripts/cdo-speed");
    let env = [one, ("STUB_ROUND_BURN_S", "")];
    let (code, text) = l.speed_by(&script, "x86_64", HELD, &env);
    assert_eq!(code, Some(0), "{text}");
    let json = l.json("state-/out/speed.json");
    assert!(json.get("timed_host").is_none(), "{json}");
    // ⟨TLS-330⟩ It says which test hooks it judged under: cdo-gate then writes no proof.
    let hooks = json["test_hooks"].as_array().unwrap();
    assert!(
        hooks.contains(&"CDO_SPEED_WARM_MIN_SECONDS".into()),
        "{json}"
    );
    // (One this test doesn't set.)
    assert!(!hooks.contains(&"CDO_SPEED_HEAT_WATCH".into()), "{json}");
}

/// cdo-gate's two questions. `--publishes-product`: 0 with the path, 3 without one, 1 with
/// the path and why it may not go out, else when it can't tell. `--may-publish`: yes without
/// product code; with it only for the proof of exactly this base and tree, this machine and
/// grammar, and the entry as it is now on master, which is open and on the base too. Product
/// code never goes out with scripts/, not from two branches either, nor with a build
/// profile unless only cargo's files change, and then (⟨TLS-330⟩) only with the owner's yes.
#[test]
fn publishing_needs_the_proof_of_this_base_tree_and_entry() {
    let l = Laptop::new();
    let of_grammar = l.grammar();
    let base = l.rev("HEAD");
    let grammar = l.path("grammar");
    let branch = |name: &str| {
        crate::git::run(&l.repo, &["checkout", "-qb", name, &base]);
    };
    branch("lane");
    let docs = l.commit(&[
        ("docs/a.md", "x"),
        ("tests/fixtures/a", "x"),
        ("scripts/new", "x"),
        ("README.md", "x"),
        (".config/nextest.toml", "x"),
        (".gitignore", "none"),
        (".mcp.json", "{}"),
    ]);
    let ask = |args: &[&str]| l.gate_says("aarch64", args);
    let publishes = "--publishes-product";
    assert_eq!(ask(&[publishes, &base, &docs]), (Some(3), String::new()));

    // A profile that can reach what ships, a new one too, in any of cargo's files, with its
    // sub-tables: beside cargo's own files only, and with the owner's yes. One for our own
    // use is product code like any.
    let fast = "[profile.release-fast]\nlto = \"fat\"";
    let ship = "[profile.release-ship]\nopt-level = 1";
    let package = "[profile.release.package.x]\nopt-level = 3";
    let other = "[profile.cdo]\nlto = true";
    let new = "[profile.mine]\ninherits = \"release\"";
    let apart = "and the same landing changes a build profile: land the profile apart";
    let alone = "and it changes a build profile";
    let cases: [(&[Var], &str); 8] = [
        (&[("Cargo.toml", fast), ("src/b.rs", "x")], apart),
        (&[("Cargo.toml", ship), ("src/b.rs", "x")], apart),
        (&[("Cargo.toml", new), ("src/b.rs", "x")], apart),
        (&[(".cargo/config.toml", package), ("src/b.rs", "x")], apart),
        (&[(".cargo/config", ship), ("build.rs", "x")], apart),
        (&[("Cargo.toml", fast), ("Cargo.lock", "x")], alone),
        (&[("Cargo.toml", fast), (".cargo/config", ship)], alone),
        (&[("Cargo.toml", other), ("src/b.rs", "x")], ""),
    ];
    for (i, (files, why)) in cases.iter().enumerate() {
        branch(&format!("profile{i}"));
        let (code, text) = ask(&[publishes, &base, &l.commit(files)]);
        let want = i32::from(!why.is_empty());
        assert_eq!(code, Some(want), "{files:?}: {text}");
        assert!(text.contains(why), "{files:?}: {text}");
    }
    // One of our own that what ships inherits, here through another and from another file,
    // counts like it.
    branch("inherits");
    let from = "[profile.release-ship]\ninherits = \"profiling\"";
    let through = "[profile.profiling]\ninherits = \"cdo\"\n[profile.cdo]\ninherits = \"release\"";
    let files = [("Cargo.toml", from), (".cargo/config.toml", through)];
    let before = l.commit(&files);
    let after = l.commit(&[(".cargo/config.toml", &format!("{through}\nopt-level = 1"))]);
    let (code, text) = ask(&[publishes, &before, &after]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(alone), "{text}");
    // ⟨TLS-341⟩ Through one of cargo's own that inherits `dev` without a word in any file.
    for built_in in ["test", "doc", "debug"] {
        branch(&format!("inherits-{built_in}"));
        let from = format!("[profile.release-ship]\ninherits = \"{built_in}\"");
        let before = l.commit(&[("Cargo.toml", &from)]);
        let after = l.commit(&[(".cargo/config.toml", "[profile.dev]\nopt-level = 1")]);
        let (code, text) = ask(&[publishes, &before, &after]);
        assert_eq!(code, Some(1), "{built_in}: {text}");
        assert!(text.contains(alone), "{built_in}: {text}");
    }

    branch("product");
    let product = l.commit(&[("src/a.rs", "x"), ("docs/a.md", "x")]);
    let tree = l.rev("HEAD^{tree}");
    let yes = (Some(0), "src/a.rs\n".to_owned());
    assert_eq!(ask(&[publishes, &base, &product]), yes);
    assert_eq!(ask(&[publishes, &product, &base]), yes, "a deletion");
    assert_eq!(ask(&[publishes, "nothing", &product]).0, Some(2));

    let may = |base: &str, commit: &str| ask(&["--may-publish", base, commit]);
    assert_eq!(may(&base, &docs), (Some(0), String::new()));
    let refused = |what: &str, why: &str| {
        let (code, text) = may(&base, &product);
        assert_eq!(code, Some(1), "{what}: {text}");
        assert!(text.contains(why), "{what}: {text}");
    };
    let blob = l.rev("master:scripts/timed-hosts");
    let proof = |base: &str, tree: &str, entry: &str| {
        format!(
            "speed-passed base={base} tree={tree} entry={entry} host=host:test grammar={of_grammar}"
        )
    };
    let file = format!("repo/.git/speed-passed/{tree}");
    let good = proof(&base, &tree, &blob);
    refused("no proof", "no proof says");
    for (what, line) in [
        ("another base", good.replace(&base, &product)),
        ("another tree", good.replace(&tree, &blob)),
        ("another entry", good.replace(&blob, &tree)),
        (
            "another machine",
            good.replace("host=host:test", "host=host:other"),
        ),
        ("another grammar", good.replace(&of_grammar, &tree)),
        // ⟨TLS-357⟩ The head's grammar other than the one its commit names, or the old shape.
        (
            "another head grammar",
            good.replace(&of_grammar, &format!("{}/{tree}", &of_grammar[..40])),
        ),
        ("one grammar", good.replace(&of_grammar, &of_grammar[..40])),
        ("two lines", format!("{good}\n{good}")),
        ("a trial", format!("{good} trial")),
    ] {
        l.put(&file, &line);
        refused(what, "no proof says");
    }
    l.put(&file, &good);
    assert_eq!(may(&base, &product), (Some(0), String::new()));
    let a = "src/parser.c";
    crate::git::run(&grammar, &["update-index", "--assume-unchanged", a]);
    refused("a grammar file git does not compare", "no proof says");
    crate::git::run(&grammar, &["update-index", "--no-assume-unchanged", a]);
    let (code, text) = may("nothing", &product);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("can't be told"), "{text}");

    // One branch of scripts and one of product code, merged: refused, its proof or not.
    crate::git::run(&l.repo, &["merge", "-q", "--no-edit", "lane"]);
    let both = l.rev("HEAD");
    let tree = l.rev("HEAD^{tree}");
    let line = proof(&base, &tree, &blob);
    l.put(&format!("repo/.git/speed-passed/{tree}"), &line);
    let mixed = "the same landing changes scripts/new: land the scripts first";
    let want = (
        Some(1),
        format!("src/a.rs\nsrc/a.rs is product code, and {mixed}\n"),
    );
    assert_eq!(ask(&[publishes, &base, &both]), want);
    let (code, text) = may(&base, &both);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(mixed), "{text}");

    // A product file moved into docs/ beside a change in scripts/: the old path counts.
    crate::git::run(&l.repo, &["checkout", "-qb", "moved", &product]);
    crate::git::run(&l.repo, &["rm", "-q", "src/a.rs"]);
    let moved = l.commit(&[("docs/moved.rs", "x"), ("scripts/new", "x")]);
    assert_eq!(ask(&[publishes, &product, &moved]), want, "a rename");

    // An entry only local master has, and a proof made under it: the base has another.
    crate::git::run(&l.repo, &["checkout", "-q", "master"]);
    l.commit(&[(
        "scripts/timed-hosts",
        &format!("[{}]", entry("open", "q-2")),
    )]);
    let newer = l.rev("master:scripts/timed-hosts");
    l.put(
        &file,
        &proof(&base, &l.rev(&format!("{product}^{{tree}}")), &newer),
    );
    refused("an unpublished entry", "is not the one in origin's master");

    // The machine's approval goes: so does what it proved.
    l.commit(&[(
        "scripts/timed-hosts",
        &format!("[{}]", entry("trial", "q-1")),
    )]);
    refused("back in trial", "for a trial by hand only");
}

/// ⟨TLS-357⟩ A grammar landing (GRM-06's case): the base names g1, the head g2, and the
/// grammar clone was moved to g2 before its land. The proof `g1/g2` lets it out; one whose base
/// half is the head's (review F2) does not; and (review L1) once the clone has moved on from
/// the head's grammar, no proof matches, with the reason said.
#[test]
fn publishing_a_grammar_landing_needs_each_sides_grammar_and_the_clone_at_the_heads() {
    let l = Laptop::new();
    let g1 = l.grammar()[..40].to_owned();
    let base = l.rev("HEAD");
    let grammar = l.path("grammar");
    crate::git::run(&l.repo, &["checkout", "-qb", "grm", &base]);
    let g2 = crate::grammar_commit(&grammar, "g2", "g2");
    crate::stamp_grammar(&l.repo, &g2, "g2");
    let head = l.commit(&[("src/a.rs", "x")]);
    let tree = l.rev("HEAD^{tree}");
    let blob = l.rev("master:scripts/timed-hosts");
    let file = format!("repo/.git/speed-passed/{tree}");
    let proof = |grammars: &str| {
        format!(
            "speed-passed base={base} tree={tree} entry={blob} host=host:test grammar={grammars}"
        )
    };
    let may = || l.gate_says("aarch64", &["--may-publish", &base, &head]);
    l.put(&file, &proof(&format!("{g1}/{g2}")));
    assert_eq!(may(), (Some(0), String::new()));
    // F2: only the base half differs.
    l.put(&file, &proof(&format!("{g2}/{g2}")));
    let (code, text) = may();
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no proof says"), "{text}");
    // L1: the clone moved on (to g3) since the proof.
    l.put(&file, &proof(&format!("{g1}/{g2}")));
    let g3 = crate::grammar_commit(&grammar, "g3", "g2");
    let (code, text) = may();
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("no proof says")
            && text.contains(&format!(
                "names grammar {}, but the grammar clone",
                &g2[..12]
            ))
            && text.contains(&format!(" is at {}", &g3[..12])),
        "{text}"
    );
    crate::git::run(&grammar, &["checkout", "-q", &g2]);
    assert_eq!(may(), (Some(0), String::new()), "back at g2");
}

/// ⟨TLS-330⟩ What only the owner may let out (no speed check, a changed build profile, a
/// changed timed-hosts list), on both hosts: the refusal prints the question to ask, and the
/// yes counts only for exactly that question, about exactly this tree on this base and every
/// reason, answered with exactly `Owner: yes`. What can be landed apart stays refused.
#[test]
fn only_the_owners_exact_yes_lifts_a_refusal() {
    let l = Laptop::new();
    let of_grammar = l.grammar();
    let base = l.rev("HEAD");
    let landing = |name: &str, files: &[Var]| {
        crate::git::run(&l.repo, &["checkout", "-qb", name, &base]);
        (l.commit(files), l.rev("HEAD^{tree}"))
    };
    let ship = ("Cargo.toml", "[profile.release-ship]\nopt-level = 1");
    let hosts = format!("[{}]", entry("open", "q-2"));
    let code = landing("code", &[("src/a.rs", "x")]);
    let profile = landing("profile", &[ship]);
    let list = landing("list", &[("scripts/timed-hosts", &hosts)]);
    let docs = landing("docs", &[("docs/a.md", "x")]);
    let scripts = landing("scripts", &[("src/a.rs", "x"), ("scripts/new", "x")]);
    let mixed = landing("mixed", &[ship, ("src/a.rs", "x")]);
    let bin = l.path("bin");
    let (publishes, may) = ("--publishes-product", "--may-publish");

    for machine in ["aarch64", "x86_64"] {
        let ask = |args: &[&str]| l.gate_says(machine, args);
        for (reasons, (commit, tree), rc) in [
            ("speed", &code, 4),
            ("speed,profile", &profile, 4),
            ("entry", &list, 3),
        ] {
            let mut question = owner_said_yes(reasons, &base, tree);
            let (code, text) = ask(&[publishes, &base, commit, "--no-speed"]);
            assert_eq!(code, Some(1), "{machine} {reasons}: {text}");
            // The question it prints is the one it takes.
            let asked = question["text"].as_str().unwrap();
            let asked = asked.strip_suffix("a test.").unwrap();
            let target = question["target"].as_str().unwrap();
            // Without `--from` the answer reaches nobody; the shell that runs it fills it in.
            let command = format!(
                "kraken coord ask --from \"$KRAKEN_AGENT\" --to owner --kind other --target '{target}' \"{asked}<task id>: <your reason>."
            );
            // (`profile` alone is asked for where the speed is proven.)
            assert!(
                text.contains(&command),
                "{machine} {reasons}: {command}: {text}"
            );
            assert!(text.contains("--owner-yes=<id>"), "{text}");
            coord_has(&bin, &question);
            let line = |q: &serde_json::Value| {
                format!(
                    "owner-yes {} {reasons} {}..{}: {}\n",
                    &OWNER_YES["--owner-yes=".len()..],
                    &base[..8],
                    &tree[..8],
                    q["text"].as_str().unwrap()
                )
            };
            let want = (Some(0), format!("cdo-gate: {}", line(&question)));
            assert_eq!(ask(&[may, &base, commit, OWNER_YES]), want, "{machine}");
            let (code, text) = ask(&[publishes, &base, commit, OWNER_YES, "--no-speed"]);
            assert_eq!(code, Some(rc), "{machine} {reasons}: {text}");
            assert!(text.ends_with(&line(&question)), "{text}");
            question["answer"] = "Owner: yes".into();
            coord_has(&bin, &question);
            assert_eq!(ask(&[may, &base, commit, OWNER_YES]).0, Some(0));
        }

        // Anything else is a no.
        let good = owner_said_yes("speed", &base, &code.1);
        let refused = |question: &serde_json::Value, commit: &str, why: &str| {
            coord_has(&bin, question);
            let (code, text) = ask(&[may, &base, commit, OWNER_YES]);
            assert_eq!(code, Some(1), "{machine}: {question}: {text}");
            assert!(
                text.contains(why),
                "{machine}: {question}: want {why:?}: {text}"
            );
        };
        let unread = "coord has no such question to the owner, or it can't be read";
        let exact = "its answer is not exactly 'Owner: yes'";
        let other_words = "its text doesn't start with";
        let about = "it is about '";
        let target = |reasons: &str, from: &str, to: &str| format!("{reasons} {from}..{to}");
        for (field, value, why) in [
            ("to", "kraken".to_owned(), unread),
            ("id", "q-20261213T100000-ffffffff".to_owned(), unread),
            (
                "answer",
                "Owner: yes, but time it first\n".to_owned(),
                exact,
            ),
            (
                "answer",
                "Owner: yes\nbut time it first\n".to_owned(),
                exact,
            ),
            ("answer", "owner: yes\n".to_owned(), exact),
            ("answer", "Noted\n".to_owned(), exact),
            ("target", target("speed", &code.0, &code.1), about),
            ("target", target("speed", &base, &docs.1), about),
            ("target", target("speed", &base, &code.1) + " x", about),
            ("target", target("fast", &base, &code.1), about),
            ("target", target("profile,speed", &base, &code.1), about),
            ("target", target("entry", &base, &code.1), other_words),
            ("text", "May the docs go out?".to_owned(), other_words),
        ] {
            let mut question = good.clone();
            question[field] = value.into();
            refused(&question, &code.0, why);
        }
        let mut open = good.clone();
        open["answer"] = serde_json::Value::Null;
        refused(&open, &code.0, exact);
        refused(&serde_json::Value::Null, &code.0, unread);
        // A landing that needs none is stopped by one that doesn't hold too.
        refused(&good, &docs.0, about);
        let (code_, text) = ask(&[may, &base, &code.0, "--owner-yes=q-1"]);
        assert_eq!(code_, Some(1), "{text}");
        assert!(text.contains("that is no coord question id"), "{text}");

        // coord's yes counts only with the file of kraken's host side: a regular file that
        // holds exactly this target on one line. The file without coord's yes: above (`open`).
        let confirmed = bin
            .join("owner-yes")
            .join(&OWNER_YES["--owner-yes=".len()..]);
        let target = good["target"].as_str().unwrap();
        let unconfirmed = |what: &str, why: &str| {
            let (code, text) = ask(&[may, &base, &code.0, OWNER_YES]);
            assert_eq!(code, Some(1), "{machine}: {what}: {text}");
            assert!(text.contains(why), "{machine}: {what}: {text}");
        };
        coord_has(&bin, &good);
        for (what, line) in [
            ("empty", String::new()),
            ("another tree", format!("speed {base}..{}\n", docs.1)),
            (
                "other reasons",
                format!("speed,profile {base}..{}\n", code.1),
            ),
            ("two lines", format!("{target}\n{target}\n")),
            ("more on the line", format!("{target} x\n")),
            ("a NUL", format!("{target}\0\n")),
            ("no line break", target.to_owned()),
        ] {
            std::fs::write(&confirmed, line).unwrap();
            unconfirmed(what, "confirmed something else");
        }
        std::fs::remove_file(&confirmed).unwrap();
        unconfirmed("no file", "has not confirmed it");
        // ⟨TLS-341⟩ A good file counts for its own question only.
        let other = confirmed.with_file_name("q-20261213T100000-0123abce");
        std::fs::write(&other, format!("{target}\n")).unwrap();
        unconfirmed("another question's file", "has not confirmed it");
        std::fs::remove_file(&other).unwrap();
        l.put("elsewhere", target);
        std::os::unix::fs::symlink(l.path("elsewhere"), &confirmed).unwrap();
        unconfirmed("a link to a good file", "has not confirmed it");
        // (A write goes through a link.)
        std::fs::remove_file(&confirmed).unwrap();

        // A good yes for other reasons than this landing needs.
        let yes = |reasons: &str, tree: &str| owner_said_yes(reasons, &base, tree);
        refused(&yes("profile", &code.1), &code.0, "no proof says");
        refused(&yes("profile", &profile.1), &profile.0, "no proof says");
        refused(
            &yes("speed", &profile.1),
            &profile.0,
            "it changes a build profile",
        );
        refused(
            &yes("speed", &list.1),
            &list.0,
            "only the owner changes that",
        );
        // Never: these two can be landed apart.
        let all = "speed,profile";
        refused(&yes(all, &scripts.1), &scripts.0, "land the scripts first");
        refused(&yes(all, &mixed.1), &mixed.0, "land the profile apart");

        // With the proof of a PASS a profile needs its own yes only, and code none, but for
        // a run that will not check the speed.
        let (blob, host) = match machine {
            "x86_64" => (machine.to_owned(), machine),
            _ => (l.rev("master:scripts/timed-hosts"), "host:test"),
        };
        for tree in [&code.1, &profile.1] {
            let proof = format!(
                "speed-passed base={base} tree={tree} entry={blob} host={host} grammar={of_grammar}"
            );
            l.put(&format!("repo/.git/speed-passed/{tree}"), &proof);
        }
        assert_eq!(ask(&[may, &base, &code.0]), (Some(0), String::new()));
        let (code_, text) = ask(&[publishes, &base, &code.0, "--no-speed"]);
        assert_eq!(code_, Some(1), "{text}");
        assert!(text.contains("not with --no-speed"), "{text}");
        let (code_, text) = ask(&[may, &base, &profile.0]);
        assert_eq!(code_, Some(1), "{text}");
        assert!(text.contains("--target 'profile "), "{text}");
        coord_has(&bin, &yes("profile", &profile.1));
        assert_eq!(ask(&[may, &base, &profile.0, OWNER_YES]).0, Some(0));
        std::fs::remove_dir_all(l.path("repo/.git/speed-passed")).unwrap();
    }
}

/// The real cdo-gate looks for the owner's yes in the one folder only kraken's host side can
/// write, set once and used once, both with nothing a caller gives (every other test runs a
/// copy with its own).
#[test]
fn the_folder_of_the_owners_yes_is_a_constant() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/cdo-gate");
    let text = std::fs::read_to_string(script).unwrap();
    let line = format!("owner_yes_dir={}", crate::gate_scripts::OWNER_YES_DIR);
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains("owner_yes_dir"))
        .collect();
    assert_eq!(lines, [line.as_str(), "    file=$owner_yes_dir/$1"]);
    assert_eq!(
        crate::gate_scripts::OWNER_YES_DIR,
        "/run/kraken-secrets/owner-yes"
    );
}

/// land's rule for product code in a branch is cdo-gate's for a landing.
#[test]
fn land_and_cdo_gate_have_one_publish_rule() {
    let rule = |script: &str, name: &str| {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
        let text = std::fs::read_to_string(from.join(script)).unwrap();
        let mut found = text.lines().filter_map(|l| l.strip_prefix(name));
        let rule = found.next().unwrap().to_owned();
        assert!(found.next().is_none(), "{script} has two {name}");
        rule
    };
    assert_eq!(
        rule("land", "presubmit_exempt="),
        rule("cdo-gate", "publish_exempt=")
    );
}

/// Scripts that build or run on CDO without the slot don't start off x86-64: exit 2, no
/// cargo call.
#[test]
fn starters_without_the_slot_refuse_off_x86_64() {
    let l = Laptop::new();
    l.put("bin/cargo", "#!/bin/sh\necho called >> \"$LAPTOP/cargo\"");
    let exe = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(l.path("bin/cargo"), exe).unwrap();
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let ws = l.path("").display().to_string();
    for (program, script, args) in [
        ("bash", "intent-cdo-check", &[ws.as_str(), &ws][..]),
        ("bash", "profile", &["alsem", "--version"]),
        ("python3", "ir-cache-acceptance", &["identity", &ws]),
    ] {
        let mut cmd = crate::clean_env::command(program);
        cmd.arg(scripts.join(script))
            .args(args)
            .current_dir(l.path(""))
            .envs(l.env(""));
        let (code, text) = said(crate::on_host(&mut cmd, "aarch64"));
        assert_eq!(code, Some(2), "{script}: {text}");
        assert!(text.contains("no CDO slot (TLS-320)"), "{script}: {text}");
        assert!(!l.path("cargo").exists(), "{script} built: {text}");
    }
}

/// No slot folder is no reason to go on only where nothing else says this is the laptop's
/// agent container (off x86-64, KRAKEN_TARGET set): there the run is refused.
/// ⟨TLS-348⟩ The repo's real scripts/timed-hosts is valid by cdo-speed's own reader: put on a
/// master as it is, every machine it names gets its entry read, never "can't be read or used"
/// (a state that is unknown, a floor that is no number, an open entry with no decision) nor
/// more or fewer than one entry. Not a pin of the values: only that a typo can't land unseen.
#[test]
fn the_real_timed_hosts_reads_as_valid() {
    let real =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/timed-hosts"))
            .unwrap();
    let json: String = real
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let entries: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert!(!entries.is_empty(), "no entry in scripts/timed-hosts");
    let l = Laptop::with(&real);
    for e in &entries {
        let machine = e["machine"].as_str().unwrap();
        let (code, text) = l.timed_host("aarch64", &[("KRAKEN_TARGET", machine)]);
        assert!(
            !text.contains("can't be read or used") && !text.contains("entries in"),
            "{machine}: {code:?} {text}"
        );
        // Read and found: 0 (open), 3 (trial), or a no that names this process's CPUs only.
        assert!(
            matches!(code, Some(0 | 3)) || text.contains("this process may use CPUs"),
            "{machine}: {code:?} {text}"
        );
    }
}

#[test]
fn an_agent_container_without_a_slot_folder_refuses() {
    let l = Laptop::new();
    l.put("file", "not a folder");
    let no_folder = l.path("file/slot").display().to_string();
    for (machine, target, goes_on) in [
        ("aarch64", "host:test", false),
        ("aarch64", "", true),
        ("x86_64", "host:test", true),
    ] {
        let mut cmd = crate::clean_env::command("bash");
        cmd.args(["-c", "source scripts/build-entry && build_entry x"])
            .current_dir(&l.repo)
            .env("CDO_SLOT_DIR", &no_folder)
            .env("KRAKEN_TARGET", target);
        let (code, text) = said(crate::on_host(&mut cmd, machine));
        let want = Some(i32::from(!goes_on));
        assert_eq!(code, want, "{machine} '{target}': {text}");
    }
}

/// However a run stops, its servers are gone before the hold ends, the hold ends with it, and
/// nothing reads as a verdict it did not earn: a failed call, the very first too (no verdict;
/// VOID when a proof was lost), a server that fails as it starts, TERM and HUP, a server
/// process that can't be ended (VOID), and an exception or an exit while one of two servers
/// is closed. The servers' folders go last, and none stays.
#[test]
fn laptop_run_lets_the_gate_go_however_it_stops() {
    let held = format!("echo 'gate-cmd: held'; {LATE}");
    let lost = format!("{HELD}; echo end >> \"$STUB_DIR/ssh-calls\"; exit 75");
    let killed =
        format!("{MID}echo 'oom_kill 4' > \"$LAPTOP/cgroup/memory.events\"\ncat >/dev/null");
    // remote-gate's ssh takes its place, so this stub's parent is cdo-speed.
    let signal = |name: &str| format!("{MID}kill -{name} $PPID\n{LATE}");
    let (term, hup) = (signal("TERM"), signal("HUP"));
    // TERM while the head's first perf attaches, a second long.
    let attaching = format!(
        "echo 'gate-cmd: held'
until ls \"$STUB_DIR\"/out/cdo-speed-head*/perf-*/ack >/dev/null 2>&1; do sleep 0.05; done
sleep 0.3; kill -TERM $PPID
{LATE}"
    );
    let slow_perf: &[Var] = &[("STUB_PERF_SLOW", "1")];
    let closes: &[Var] = &[("STUB_STRAY_S", "5"), ("CDO_SPEED_CLOSE_WAIT_S", "1")];
    let fail: &[Var] = &[("STUB_FAIL_CALL_HEAD", "2")];
    let first: &[Var] = &[("STUB_FAIL_CALL_BASE", "1")];
    let init: &[Var] = &[("STUB_INIT_FAIL_HEAD", "1")];
    let stray: &[Var] = &[("STUB_STRAY_S", "3"), ("CDO_SPEED_CLOSE_WAIT_S", "1")];
    // cdo-speed after some lines of Python.
    let driver = |lines: &str| {
        format!(
            "import errno, os, runpy, shutil, sys
{lines}
sys.argv = [os.environ['LAPTOP'] + '/repo/scripts/cdo-speed', *sys.argv[1:]]
runpy.run_path(sys.argv[0], run_name='__main__')"
        )
    };
    // From the n-th server's end on, ending one raises. Four servers are closed before the
    // round, whose two then both fail.
    let closing = |n: usize, error: &str| {
        driver(&format!(
            "import subprocess
real, ended = subprocess.Popen, []
def popen(args, *a, **k):
    p = real(args, *a, **k)
    if 'mcp' in args:
        wait = p.wait
        def ends(*a, **k):
            rc = wait(*a, **k)
            if p not in ended:
                ended.append(p)
            if ended.index(p) >= {n} - 1:
                raise {error}
            return rc
        p.wait = ends
    return p
subprocess.Popen = popen"
        ))
    };
    // TERM just as a process has started, before cdo-speed knows it, or as it waits for
    // head's server to end.
    let at = |which: &str, then: &str| {
        driver(&format!(
            "import signal, subprocess
real = subprocess.Popen
def popen(args, *a, **k):
    p = real(args, *a, **k)
    stop = lambda: os.kill(os.getpid(), signal.SIGTERM)
    if {which}:
        {then}
    return p
subprocess.Popen = popen"
        ))
    };
    let server_starts = at("str(args[0]).endswith('alsem-head')", "stop()");
    let perf_starts = at("'-p' in args and 'stat' in args", "stop()");
    let server_ends = at(
        "str(args[0]).endswith('alsem-head')",
        "wait = p.wait; p.wait = lambda *a, **k: (stop(), wait(*a, **k))[1]",
    );
    // TERM while the second server's folder is removed and another server is open, on a disk
    // that takes its time: neither TERM nor the gate waits for a folder.
    let folder_goes = driver(
        "import signal, time
real, gone = shutil.rmtree, []
def bad(text):
    with open(os.environ['LAPTOP'] + '/bad', 'a') as f:
        f.write(text + '\\n')
def slow(path, *a, **k):
    if os.path.basename(path).startswith('cdo-speed-'):
        gone.append(path)
        if len(gone) == 2:
            os.kill(os.getpid(), signal.SIGTERM)
            time.sleep(0.5)
            bad('TERM waited for the folder')
        with open(os.environ['STUB_DIR'] + '/ssh-calls') as f:
            if len(gone) > 2 and f.read().splitlines()[-1] != 'end':
                bad('the gate waited for a folder')
    real(path, *a, **k)
shutil.rmtree = slow",
    );
    let raises = closing(5, "RuntimeError('cleanup')");
    let exits = closing(2, "SystemExit(5)");
    let in_round = format!("{IN_ROUND}kill -TERM $PPID\n{LATE}");
    let no_pidfd = driver(
        "def none(pid, flags=0):
    raise OSError(errno.EMFILE, 'Too many open files')
os.pidfd_open = none",
    );
    let failed = "CANNOT RUN: call failed: r0.1 ";
    // gate-cmd's answer, the stubs, the driver, then: the exit, a text, the verdict.
    type Stop<'a> = (&'a str, &'a [Var<'a>], &'a str, i32, &'a str, &'a str);
    let cases: [Stop; 16] = [
        (&held, fail, "", 2, failed, "CANNOT RUN"),
        (&held, first, "", 2, failed, "CANNOT RUN"),
        (&lost, fail, "", 66, "(exit 75)", "VOID"),
        (&killed, fail, "", 2, "(3 -> 4)", "CANNOT RUN"),
        (&held, init, "", 2, "initialize failed", "CANNOT RUN"),
        (&lost, init, "", 66, "(exit 75)", "VOID"),
        (&term, &[], "", 143, "", "none"),
        (&hup, &[], "", 129, "", "none"),
        (&attaching, slow_perf, "", 143, "", "none"),
        (&held, &[], &server_starts, 143, "", "none"),
        (&held, &[], &perf_starts, 143, "", "none"),
        (&held, closes, &server_ends, 143, "", "none"),
        (&held, &[], &folder_goes, 143, "", "none"),
        (
            HELD, // not `held`: the stray process is there as the hold ends
            stray,
            &no_pidfd,
            66,
            "left processes that could not be ended",
            "VOID",
        ),
        (&in_round, &[], &raises, 1, "RuntimeError: cleanup", "none"),
        (&held, fail, &exits, 5, "", "none"),
    ];
    std::thread::scope(|s| {
        for (ssh, env, driver, exit, why, verdict) in cases {
            s.spawn(move || {
                let l = Laptop::new();
                let script = if driver.is_empty() {
                    l.repo.join("scripts/cdo-speed")
                } else {
                    l.put("driver.py", driver);
                    l.path("driver.py")
                };
                let (code, text) = l.speed_by(&script, "aarch64", ssh, env);
                let case = format!("{env:?} {ssh} {driver}: {text}");
                assert_eq!(code, Some(exit), "{case}");
                assert!(text.contains(why), "{case}");
                assert_eq!(l.verdict(), verdict, "{case}");
                assert_eq!(l.ssh_calls().last().unwrap(), "end", "{case}");
                assert!(!text.contains("cdo-speed: PASS"), "{case}");
                let bad = std::fs::read_to_string(l.path("bad")).unwrap_or_default();
                assert_eq!(bad, "", "{case}");
                for entry in std::fs::read_dir(l.state("out")).unwrap() {
                    let name = entry.unwrap().file_name().into_string().unwrap();
                    assert!(!name.starts_with("cdo-speed-"), "{name} stays: {case}");
                }
            });
        }
    });
}
