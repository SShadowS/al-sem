//! ⟨TLS-59⟩ `scripts/land`: build a landing branch, gate it, push only on
//! request. Every test runs the script on a repository of its own, with stub
//! `scripts/ci-steps`, `scripts/cdo-gate` and `scripts/merge-and-push` that log
//! their calls (and, for ci, run a hook), so nothing real is gated, merged or
//! pushed.
use crate::clean_env::clean_env;
use crate::git;
use std::path::{Path, PathBuf};

const LAND: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/land");
/// ⟨TLS-412⟩ A line of the fixture's private source (40+ characters): a landing that
/// copies it is refused before any push.
const PRIVATE_LINE: &str = "the fixture's private routine body, never to be published";

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
    main: PathBuf,
    gate: PathBuf,
}

/// Whatever CDO slot holder a test leaves in its slot folder (a failing test,
/// a mutation run) ends with it, and every other process naming that slot
/// folder (TLS-178: a keeper, a stub's poller; three sweeps, as `Slot`'s).
impl Drop for Repo {
    fn drop(&mut self) {
        let holder = std::fs::read_to_string(self.root.join("slot/status"))
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("holder_pid="))
                    .and_then(|p| p.parse::<i32>().ok())
            });
        if let Some(pid) = holder {
            // SAFETY: SIGKILL to the holder this test's slot started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        crate::cdo_slot::teardown_slot(&self.root.join("slot"));
    }
}

impl Repo {
    /// The stubs' calls, the temporary root cut out of each (`CDO_WS` is
    /// `<root>/cdo-ws`, so cdo-gate's call reads `cdo-gate --skip-proven /cdo-ws`).
    fn calls(&self) -> Vec<String> {
        let root = self.root.to_str().unwrap();
        std::fs::read_to_string(self.root.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.replace(root, ""))
            .collect()
    }
    /// ⟨TLS-325⟩ The scripts land runs from: links to the real ones, but `mem-floor`
    /// states a container with no limit. land refuses the hook that states it
    /// elsewhere (`CDO_GATE_CGROUP`), and with the machine's own limit a 10 GB gate
    /// container gave other answers than server1.
    fn scripts(&self) -> PathBuf {
        self.root.join("scripts")
    }
    /// ⟨TLS-228⟩ The shared grammar clone (`TREE_SITTER_AL_PATH`).
    fn grammar(&self) -> PathBuf {
        self.root.join("grammar")
    }
    /// ⟨TLS-228⟩ land's own grammar checkout (`LAND_GRAMMAR`).
    fn land_grammar(&self) -> PathBuf {
        self.root.join("land-grammar")
    }
    /// ⟨TLS-228⟩ The stub gh's folder (its answers and `calls`).
    fn gh_dir(&self) -> PathBuf {
        self.root.join("gh")
    }
    /// The stub gh's calls, in order.
    fn gh_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.gh_dir().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
    /// The branches origin has beside master.
    fn remote_branches(&self) -> Vec<String> {
        self.git(
            &self.root.join("origin.git"),
            &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
        )
        .lines()
        .filter(|b| *b != "master")
        .map(str::to_string)
        .collect()
    }
    /// PATH with the stubs in `bin` first.
    fn bin_path(&self) -> String {
        format!(
            "{}:{}",
            self.root.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }
    /// The environment of a `--gh-ci` run: the stub gh first on PATH, short
    /// waits, and `extra`.
    fn gh_env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let path = self.bin_path();
        let mut env: Vec<(String, String)> = [
            ("PATH", path.as_str()),
            ("STUB_GH_DIR", self.gh_dir().to_str().unwrap()),
            ("STUB_GATE", self.gate.to_str().unwrap()),
            ("LAND_GH_POLL_S", "1"),
            ("LAND_GH_TIMEOUT_S", "60"),
            ("LAND_GH_ERR_S", "10"),
            ("LAND_CDO_STOP_S", "3"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        env
    }
    /// `land --gh-ci <args>` with the stub gh answering `list` (`run list`'s
    /// JSON) and `views` (`run view`'s answers, in order).
    fn gh_land(
        &self,
        args: &[&str],
        list: &str,
        views: &[&str],
        extra: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        self.gh_answers(list, views);
        let env = self.gh_env(extra);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut all = vec!["--gh-ci"];
        all.extend_from_slice(args);
        self.land(&all, &env)
    }
    fn gh_answers(&self, list: &str, views: &[&str]) {
        let d = self.gh_dir();
        for f in ["calls", "dispatched", "errors", "title"] {
            let _ = std::fs::remove_file(d.join(f));
        }
        std::fs::write(d.join("list"), list).unwrap();
        std::fs::write(d.join("views"), views.join("\n") + "\n").unwrap();
    }
    /// The one run folder's `verdict`.
    fn verdict(&self) -> String {
        let run = std::fs::read_dir(self.root.join("logs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .max()
            .unwrap();
        std::fs::read_to_string(run.join("verdict")).unwrap()
    }
    fn reset_calls(&self) {
        let _ = std::fs::remove_file(self.root.join("calls"));
    }
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        String::from_utf8(git::run(dir, args).stdout)
            .unwrap()
            .trim()
            .to_string()
    }
    fn refs(&self) -> String {
        self.git(
            &self.main,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    }
    fn landing_branches(&self) -> Vec<String> {
        self.git(
            &self.main,
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/landing/",
            ],
        )
        .lines()
        .map(str::to_string)
        .collect()
    }
    /// `scripts/land --worktree <gate> <args>` with extra environment `env`
    /// (a stub's exit: `("STUB_CI_STEPS_RC", "1")`; ci's hook:
    /// `("STUB_CI_STEPS_HOOK", "<sh>")`); (exit, stdout + stderr).
    fn land(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let out = self
            .land_cmd(&self.scripts().join("land"), args, env)
            .output()
            .expect("run scripts/land");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }
    /// The command `land` runs, with the land script `script`.
    fn land_cmd(
        &self,
        script: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> std::process::Command {
        // ⟨TLS-325⟩ Never beside the real mem-floor: it reads this machine's limit.
        let floor = std::fs::canonicalize(script.with_file_name("mem-floor")).unwrap();
        assert!(
            !floor.starts_with(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")),
            "land would read this machine's memory limit: start it from Repo::scripts()"
        );
        let mut cmd = std::process::Command::new("bash");
        cmd.arg(script).arg("--worktree").arg(&self.gate).args(args);
        clean_env(&mut cmd);
        // ⟨TLS-178⟩ land refuses every declared test hook, cdo-slot's keeper
        // hook (set by clean_env) included; its own keepers are bound to it
        // (`--bind "$$"`), so they end with it. Removed before the caller's
        // `env`, so a test can still pass the hook to see land refuse it.
        crate::cdo_slot::owned(&mut cmd)
            .env_remove("CDO_SLOT_TEST_KEEPER_OWNER")
            // ⟨TLS-237⟩ So is clean_env's suspend log hook; land reads no log
            // itself and its gates here are stubs, which read none either.
            .env_remove("CDO_SLEEP_LOG")
            // ⟨TLS-311⟩ And its thermal zone hook; the stub gates read no zone.
            .env_remove("CDO_SPEED_THERMAL_DIR")
            // ⟨TLS-322⟩ And its cgroup hook; the mem-floor beside land states the
            // container instead (TLS-325, `Repo::scripts`).
            .env_remove("CDO_GATE_CGROUP")
            // ⟨TLS-449⟩ And its stand-in goldens store (a test hook land refuses).
            .env_remove("CDO_GATE_TEST_GOLDENS")
            // ⟨TLS-308⟩ And clean_env's throwaway CARGO_TARGET_DIR, a build
            // override land refuses; its gates here are stubs that build nothing.
            .env_remove("CARGO_TARGET_DIR")
            // Stub scripts: a HOME of its own (TLS-115).
            .env("HOME", &self.root)
            .env("LAND_LOGS", self.root.join("logs"))
            .env("FLOW_LOG", self.root.join("flow.jsonl"))
            .env("LAND_MEM_MIN_GB", "0")
            // A CDO slot of its own (TLS-60), held for this session.
            .env("CDO_SLOT_DIR", self.root.join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            .env("CDO_SLOT_POLL_S", "1")
            // No real wait for builds (clean_env names none of this host's).
            .env("CDO_SLOT_TIMED_GRACE_S", "0")
            .env("CLAUDE_CODE_SESSION_ID", "land-test")
            .env("CDO_WS", self.root.join("cdo-ws"))
            // ⟨TLS-228⟩ A shared grammar clone of its own, and land's checkout.
            .env("TREE_SITTER_AL_PATH", self.grammar())
            .env("LAND_GRAMMAR", self.land_grammar())
            // ⟨TLS-412⟩ The privacy scan's folders (the fixture's own; never this host's).
            .env("ALSEM_PRIVACY_DIR", self.root.join("privacy"))
            .env("ALSEM_PRIVACY_DO", self.root.join("private-do"))
            .env("ALSEM_PRIVACY_CDO", self.root.join("private-cdo"))
            .env("STUB_LOG", self.root.join("calls"));
        for (k, v) in env {
            cmd.env(k, v);
        }
        // ⟨TLS-322⟩ On x86-64: the local path and product landings are refused
        // elsewhere (a test of that puts `aarch64` in front).
        crate::on_host(&mut cmd, "x86_64");
        cmd
    }
    /// `scripts/cdo-slot <args>` on this repo's slot, as Claude session
    /// `session` (no Claude PID: never stale); (exit, stdout + stderr).
    fn slot(&self, session: &str, args: &[&str]) -> (Option<i32>, String) {
        let mut cmd = std::process::Command::new("bash");
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot"))
            .args(args);
        clean_env(&mut cmd);
        let out = crate::on_host(crate::cdo_slot::owned(&mut cmd), "x86_64")
            .env("CDO_SLOT_DIR", self.root.join("slot"))
            .env("CDO_SLOT_MEM_MIN_GB", "0")
            // A timed acquire waits for no build of this host (TLS-267's tests).
            .env("CDO_SLOT_TIMED_GRACE_S", "0")
            .env("CDO_SLOT_BUILD_NAMES", "tls89-none")
            .env("CDO_SLOT_BUILD_SCRIPTS", "tls89-none")
            .env("CLAUDE_CODE_SESSION_ID", session)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }
    /// A branch from master that writes `files` and commits.
    fn branch(&self, name: &str, files: &[(&str, &[u8])]) {
        git::run(&self.main, &["switch", "-qc", name, "master"]);
        for (path, bytes) in files {
            let path = self.main.join(path);
            // A switch removes a folder its branch emptied.
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        git::run(&self.main, &["add", "-A"]);
        git::run(&self.main, &["commit", "-qm", name]);
        git::run(&self.main, &["switch", "-q", "master"]);
    }
    /// ⟨TLS-357⟩ Branch `name` from master, its stamp and sidecar naming grammar `named`
    /// (a commit or a prefix) with the node-types of tag `types`.
    fn grammar_branch(&self, name: &str, named: &str, types: &str) {
        git::run(&self.main, &["switch", "-qc", name, "master"]);
        crate::stamp_grammar(&self.main, named, types);
        git::run(&self.main, &["commit", "-qam", name]);
        git::run(&self.main, &["switch", "-q", "master"]);
    }
}

fn changelog(entries: &str, old: &str) -> String {
    format!("# Changelog\n\n## [Unreleased]\n\n{entries}### Old\n\n{old}\n")
}

/// A master with the three stub scripts, a CHANGELOG and `a.txt`; branches
/// `tools/tls-58-x` and `tools/tls-59-x` each add a CHANGELOG entry at the
/// same place (a CHANGELOG-only conflict of additions) and a file of their
/// own; `tools/tls-60-bad` changes `a.txt`, which master changes too after
/// it. The gate worktree sits on a detached master.
fn repo() -> Repo {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let main = root.join("main");
    let gate = root.join("gate");
    std::fs::create_dir_all(main.join("scripts")).unwrap();
    std::fs::create_dir_all(root.join("cdo-ws")).unwrap();
    // ⟨TLS-228⟩ A grammar clone with two commits (`v1`, then HEAD `v2`), each
    // writing `src/parser.c`; ⟨TLS-357⟩ and its own `src/node-types.json`. Master names
    // `v2` (its stamp and sidecar), so every branch does.
    let grammar = root.join("grammar");
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    git::run(&grammar, &["init", "-q", "-b", "main"]);
    let mut v2 = String::new();
    for v in ["v1", "v2"] {
        v2 = crate::grammar_commit(&grammar, v, v);
        git::run(&grammar, &["tag", v]);
    }
    git::run(&main, &["init", "-q", "-b", "master"]);
    crate::stamp_grammar(&main, &v2[..8], "v2");
    // ⟨TLS-299 r2⟩ A passing `ci-steps all` stub writes land's handoff file
    // (CI_STEPS_RESULT, with land's CI_STEPS_TOKEN and the tree), as the real one does,
    // unless STUB_CI_NO_OWN is set; STUB_CI_OWN_TOKEN / STUB_CI_OWN_TREE replace them.
    // STUB_CI_OWN_TWICE writes the same good line twice (not one whole line).
    let ci_own = "if [ \"$1\" = all ] && [ \"${STUB_CI_STEPS_RC:-0}\" = 0 ] && [ -z \"$STUB_CI_NO_OWN\" ]; then \
                  l=\"all $(date -Iseconds) local tree=${STUB_CI_OWN_TREE:-$(git rev-parse HEAD^{tree})} \
                  token=${STUB_CI_OWN_TOKEN:-$CI_STEPS_TOKEN} run=stub\"; printf '%s\\n' \"$l\" > \"$CI_STEPS_RESULT\"; \
                  [ -z \"$STUB_CI_OWN_TWICE\" ] || printf '%s\\n' \"$l\" >> \"$CI_STEPS_RESULT\"; fi\n";
    // ⟨TLS-330⟩ A passing `cdo-gate` stub on x86-64 leaves the proof of its speed PASS, as
    // the real one does, unless STUB_NO_PROOF is set or it ran with --no-speed.
    let proof = "case \" $* \" in *' --no-speed '*|*' --may-publish '*) ;; *)\n\
                 if [ \"$(uname -m)\" = x86_64 ] && [ \"${STUB_CDO_GATE_RC:-0}\" = 0 ] && [ -z \"$STUB_NO_PROOF\" ]; then\n\
                 d=$(git rev-parse --path-format=absolute --git-common-dir)/speed-passed; mkdir -p \"$d\"\n\
                 t=$(git rev-parse 'HEAD^{tree}'); g=$(git -C \"$TREE_SITTER_AL_PATH\" rev-parse HEAD)\n\
                 echo \"speed-passed base=$(git rev-parse master) tree=$t entry=x86_64 \
                 host=x86_64 grammar=${STUB_BASE_GRAMMAR:-$g}/$g\" > \"$d/$t\"\n\
                 fi ;; esac\n";
    for (stub, var, extra) in [
        ("ci-steps", "CI_STEPS", ci_own),
        ("cdo-gate", "CDO_GATE", proof),
        ("merge-and-push", "MERGE_AND_PUSH", ""),
    ] {
        let path = main.join("scripts").join(stub);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"{stub} $*\" >> \"$STUB_LOG\"\n\
                 [ -z \"$STUB_{var}_HOOK\" ] || eval \"$STUB_{var}_HOOK\"\n\
                 {extra}exit ${{STUB_{var}_RC:-0}}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // ⟨TLS-299 r1⟩ land runs only as the main checkout's own copy: here a link to
    // the real one (land compares real paths).
    std::os::unix::fs::symlink(LAND, main.join("scripts/land")).unwrap();
    // ⟨TLS-246⟩ land reclaims with the main checkout's prune-worktrees: here the
    // real one, run with an empty PRUNE_WORKTREES_TEST_PIDS, so the scan reads
    // no process of the host (a GitHub runner's root daemons are unreadable,
    // and the real scan rightly refuses on them). ⟨TLS-299⟩ A test names the pids
    // its `--busy` drain reads in `<root>/busy-pids`, and a stand-in /proc in
    // `<root>/busy-pids-proc` (land refuses the hooks themselves).
    std::fs::write(
        main.join("scripts/prune-worktrees"),
        format!(
            "import os, sys\n\
             b = {:?}\n\
             os.environ['PRUNE_WORKTREES_TEST_PIDS'] = open(b).read().strip() if os.path.exists(b) else ''\n\
             if os.path.exists(b + '-proc'): os.environ['PRUNE_WORKTREES_TEST_PROC'] = b + '-proc'\n\
             os.execvp('python3', ['python3', {:?}, *sys.argv[1:]])\n",
            root.join("busy-pids"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/prune-worktrees")
        ),
    )
    .unwrap();
    std::fs::write(main.join("CHANGELOG.md"), changelog("", "- old")).unwrap();
    std::fs::write(main.join("a.txt"), "base\n").unwrap();
    git::run(&main, &["add", "-A"]);
    git::run(&main, &["commit", "-qm", "base"]);
    let r = Repo {
        _dir: dir,
        root,
        main,
        gate,
    };
    for t in ["58", "59"] {
        let entry = changelog(&format!("### Added (TLS-{t})\n\n- entry {t}\n\n"), "- old");
        r.branch(
            &format!("tools/tls-{t}-x"),
            &[
                ("CHANGELOG.md", entry.as_bytes()),
                (&format!("f{t}.txt"), t.as_bytes()),
            ],
        );
    }
    r.branch("tools/tls-60-bad", &[("a.txt", b"branch\n")]);
    std::fs::write(r.main.join("a.txt"), "master\n").unwrap();
    git::run(&r.main, &["commit", "-qam", "master moves"]);
    git::run(
        &r.main,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            r.gate.to_str().unwrap(),
            "master",
        ],
    );
    // ⟨TLS-228⟩ A bare origin, and the stub gh (`bin/gh`; only --gh-ci tests put
    // `bin` on PATH).
    let origin = r.root.join("origin.git");
    git::run(&r.root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git::run(
        &r.main,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    // ⟨TLS-322⟩ --gh-ci compares a landing with origin's master.
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    // ⟨TLS-299⟩ The operator's designation file: this main checkout, gate worktree
    // and land grammar checkout (real paths).
    let real = std::fs::canonicalize(&r.root).unwrap();
    std::fs::write(
        r.main.join(".git/alsem-designated"),
        format!(
            "main={}\nland-worktree={}\nland-grammar={}\n",
            real.join("main").display(),
            real.join("gate").display(),
            real.join("land-grammar").display()
        ),
    )
    .unwrap();
    // The grammar clone at `<main>/tree-sitter-al` (ignored there).
    std::os::unix::fs::symlink(r.grammar(), r.main.join("tree-sitter-al")).unwrap();
    std::fs::write(r.main.join(".git/info/exclude"), "tree-sitter-al\n").unwrap();
    // ⟨TLS-299 r1⟩ The operator's hook step: the absolute core.hooksPath.
    git::run(
        &r.main,
        &[
            "config",
            "core.hooksPath",
            real.join("main/scripts/git-hooks").to_str().unwrap(),
        ],
    );
    std::fs::create_dir_all(r.scripts()).unwrap();
    for e in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts")).unwrap() {
        let e = e.unwrap();
        if e.file_name() != "mem-floor" {
            std::os::unix::fs::symlink(e.path(), r.scripts().join(e.file_name())).unwrap();
        }
    }
    // ⟨TLS-412⟩ land's privacy scan (before any push) reads private folders of its own:
    // an empty partner list, one private source file, and a public snapshot of it.
    std::fs::create_dir_all(r.root.join("privacy")).unwrap();
    std::fs::write(r.root.join("privacy/partners.txt"), "# none\n").unwrap();
    std::fs::write(r.root.join("privacy/owners.txt"), "OWN\n").unwrap();
    std::fs::write(r.root.join("privacy/files.txt"), "Dep.Codeunit.al\n").unwrap();
    std::fs::write(r.root.join("privacy/names.txt"), "Broom Depth\n").unwrap();
    for (d, extra) in [
        ("private-do", "codeunit 50101 \"Unreleased Helper\" { }\n"),
        ("private-cdo", ""),
    ] {
        std::fs::create_dir_all(r.root.join(d)).unwrap();
        std::fs::write(
            r.root.join(d).join("Main.Codeunit.al"),
            format!("codeunit 50100 \"Released Main\"\n{{\n    // {PRIVATE_LINE}\n}}\n{extra}"),
        )
        .unwrap();
    }
    let gate = r.scripts().join("cdo-gate");
    crate::gate_scripts::own_owner_yes_folder(&gate, &r.root.join("bin"));
    std::fs::write(
        r.scripts().join("mem-floor"),
        format!(
            "source '{}/scripts/mem-floor'\ncgroup_dir='{}'\n",
            env!("CARGO_MANIFEST_DIR"),
            crate::clean_env::NO_HOST_CGROUP
        ),
    )
    .unwrap();
    std::fs::create_dir_all(r.gh_dir()).unwrap();
    let bin = r.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("gh"), GH_STUB).unwrap();
    std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    r
}

/// ⟨TLS-228⟩ The stub `gh`. It logs each call to `<STUB_GH_DIR>/calls` and
/// answers from that folder: `auth status` exits STUB_GH_AUTH_RC; `workflow
/// run` runs STUB_GH_DISPATCH_HOOK, marks the dispatch and exits
/// STUB_GH_DISPATCH_RC; `run list` prints
/// `list` (`[]` before a dispatch or without one); `run view` prints the first
/// line of `views` and drops it unless it is the last (which then repeats);
/// `run cancel` exits 0 (or hangs, with STUB_GH_CANCEL_HANG). `@SHA@` in an answer is the gate worktree's HEAD (the
/// landing commit), `@TITLE@` the run name ci.yml gives the dispatch (`land
/// <land_id>`). While `errors` holds a number above 0, `run list` and `run
/// view` count it down and fail.
const GH_STUB: &str = r#"#!/bin/bash
d=${STUB_GH_DIR:?}
echo "gh $*" >> "$d/calls"
sha() { git -C "$STUB_GATE" rev-parse HEAD; }
fill() { sed -e "s/@SHA@/$(sha)/g" -e "s|@TITLE@|$(cat "$d/title" 2>/dev/null)|g"; }
for a in "$@"; do
    case "$a" in land_id=*) echo "land ${a#land_id=}" > "$d/title" ;; esac
done
err() {
    [ -s "$d/errors" ] || return 1
    n=$(<"$d/errors")
    [ "$n" -gt 0 ] || return 1
    echo $((n - 1)) > "$d/errors"
    echo "stub: gh error $n" >&2
}
case "$1 $2" in
    "auth status") exit "${STUB_GH_AUTH_RC:-0}" ;;
    "workflow run") eval "${STUB_GH_DISPATCH_HOOK:-}"; touch "$d/dispatched"; exit "${STUB_GH_DISPATCH_RC:-0}" ;;
    "run list")
        err && exit 1
        if [ -e "$d/dispatched" ] && [ -f "$d/list" ]; then fill < "$d/list"; else echo '[]'; fi ;;
    "run view")
        err && exit 1
        line=$(head -n 1 "$d/views")
        [ "$(wc -l < "$d/views")" -le 1 ] || sed -i 1d "$d/views"
        echo "$line" | fill ;;
    "run cancel") [ -z "$STUB_GH_CANCEL_HANG" ] || exec sleep 60; exit 0 ;;
    *) echo "stub gh: unknown call: $*" >&2; exit 9 ;;
esac
"#;

/// ⟨TLS-149⟩ A red ci quotes perf-bounds' verdict line under land's, load and
/// all: it holds no FAIL (`exit 101; UNDER LOAD: ...`), so the FAIL filter
/// missed it (review r1, sol). A perf-bounds that passed (exit 0) is not quoted.
///
/// Proof (2026-11-27): the new perf-bounds `grep` in land's `verdict` commented
/// out -> FAILED (the line not quoted); restored -> passed.
#[test]
fn land_quotes_a_failed_perf_bounds_verdict() {
    let r = repo();
    let line = "ci-steps: perf-bounds timing: 18662 ms, exit 101; UNDER LOAD: this cgroup's CPU stall share was 3 %; the host's CPU stall share was 36 % (above 15 %)";
    let hook = format!("echo \"{line}\"; echo 'ci-steps: FAILED at perf-bounds'");
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[("STUB_CI_STEPS_RC", "1"), ("STUB_CI_STEPS_HOOK", &hook)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("land: [ci] FAILED, exit 1 ("), "{text}");
    assert!(text.contains(&format!("land:   | {line}\n")), "{text}");

    let passed =
        "ci-steps: perf-bounds timing: 9000 ms, exit 0; (this cgroup's CPU stall share was 1 %)";
    let hook = format!("echo \"{passed}\"; echo 'ci-steps: FAILED at test'");
    let (code, text) = r.land(
        &["tools/tls-59-x"],
        &[("STUB_CI_STEPS_RC", "1"), ("STUB_CI_STEPS_HOOK", &hook)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        !text.contains("land:   | ci-steps: perf-bounds timing"),
        "{text}"
    );
}

/// ⟨TLS-290⟩ A landing's tests stay on server1 by rule: land unsets
/// ALSEM_REMOTE_GATE, so its ci-steps (stubbed here, logging the switch) never
/// sees it, inherited or not. Proof in /work/.al-sem/tools-notes/tls290/proofs.md.
#[test]
fn land_never_passes_the_remote_switch_on() {
    let r = repo();
    let hook = "echo \"remote=${ALSEM_REMOTE_GATE-unset}\" >> \"$STUB_LOG\"";
    let (_, text) = r.land(
        &["tools/tls-58-x"],
        &[("ALSEM_REMOTE_GATE", "1"), ("STUB_CI_STEPS_HOOK", hook)],
    );
    let calls = r.calls();
    assert!(
        calls.iter().any(|c| c.starts_with("ci-steps ")),
        "{calls:?}: {text}"
    );
    assert!(
        calls
            .iter()
            .filter(|c| c.starts_with("remote="))
            .all(|c| c == "remote=unset")
            && calls.iter().any(|c| c == "remote=unset"),
        "{calls:?}: {text}"
    );
}

/// ⟨TLS-412⟩ A landing that would publish text the privacy scan refuses (here a copied
/// private line) stops before any gate or push with `--push` (and `--gh-ci`, which
/// pushes landing/*); a scan that cannot run refuses too. Without either nothing is
/// published, so nothing is scanned and the gates run.
#[test]
fn land_scans_what_it_would_publish_before_any_push() {
    let r = repo();
    // The private file's whole line (its `//` included): the rule matches whole lines.
    let leak = format!("notes\n    // {PRIVATE_LINE}\n");
    r.branch("tools/tls-412-leak", &[("leak.txt", leak.as_bytes())]);
    let before = r.remote_branches();
    let (code, text) = r.land(&["--push", "tools/tls-412-leak"], &[]);
    assert_ne!(code, Some(0), "{text}");
    assert!(
        // The branch's commit and land's merge commit each add the line.
        text.contains("the privacy scan found text that may not be published ("),
        "{text}"
    );
    assert!(text.contains("nothing pushed"), "{text}");
    assert!(
        !text.contains(PRIVATE_LINE),
        "the scan never prints the text: {text}"
    );
    assert!(r.calls().is_empty(), "no gate ran: {:?}", r.calls());
    assert_eq!(r.remote_branches(), before);

    // A scan that cannot run (no partner list) refuses as well.
    r.reset_calls();
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[(
            "ALSEM_PRIVACY_DIR",
            r.root.join("no-privacy").to_str().unwrap(),
        )],
    );
    assert_ne!(code, Some(0), "{text}");
    assert!(
        text.contains("the privacy scan could not run (exit 2"),
        "{text}"
    );
    assert!(r.calls().is_empty(), "{:?}", r.calls());

    // No --push: nothing is published, so the leak is no refusal here.
    r.reset_calls();
    let (code, text) = r.land(&["tools/tls-412-leak"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("privacy scan"), "{text}");
}

/// ⟨TLS-190⟩ A step's VOID (exit 66 AND that script's own line: `ci-steps:
/// VOID at '<step>'`, `cdo-gate: VOID`) stops land with VOID, exit 66, `ci 66`
/// in the run's verdict, and never pushes, `--push` or not. A 66 without the
/// line is FAILED (exit 1): bare, or with `VOID` only inside other output (a
/// test's captured text earlier in the log, an indented copy, cdo-speed's own
/// line in cdo-gate's log). The stubs print the lines (the precondition stated
/// by assignment); each script's own decision is tested in gate_scripts.
///
/// Planned proofs: `step_void` always false -> the first case says FAILED,
/// exit 1 (red); the ci stop line removed so a VOID ci runs on -> cdo-gate and
/// merge-and-push are called (red); `grep -qE 'VOID'` loosely in `step_void`
/// -> the foreign-66 cases say VOID (red).
#[test]
fn land_stops_on_a_void_step_and_never_pushes() {
    let r = repo();
    let ci_void = "echo 'test t ... FAILED'; echo \"ci-steps: VOID at 'perf-bounds'\"";
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[("STUB_CI_STEPS_RC", "66"), ("STUB_CI_STEPS_HOOK", ci_void)],
    );
    assert_eq!(code, Some(66), "{text}");
    assert!(
        text.contains("land: [ci] VOID, exit 66 (re-run: see the step's VOID line below;"),
        "{text}"
    );
    // ⟨TLS-312⟩ The reason is the step's own line, quoted, never an assumed one.
    assert!(!text.contains("a host suspend overlapped"), "{text}");
    assert!(
        text.contains("land:   | ci-steps: VOID at 'perf-bounds'"),
        "{text}"
    );
    assert!(!text.contains("FAILED, exit"), "{text}");
    assert!(
        text.contains("land: VOID at ci: re-run scripts/land; cdo-gate not run, nothing pushed ("),
        "{text}"
    );
    assert_eq!(
        r.calls(),
        ["ci-steps all"],
        "a VOID ci runs nothing after it"
    );
    let run = std::fs::read_dir(r.root.join("logs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let verdict = std::fs::read_to_string(run.join("verdict")).unwrap();
    assert!(verdict.contains("\nci 66 "), "{verdict}");
    let flow = std::fs::read_to_string(r.root.join("flow.jsonl")).unwrap();
    assert!(
        flow.lines()
            .any(|l| l.contains("\"phase\":\"ci\"") && l.contains("\"rc\":66")),
        "{flow}"
    );

    // cdo-gate's VOID: the same stop, after ci, still no push.
    r.reset_calls();
    let (code, text) = r.land(
        &["--push", "tools/tls-59-x"],
        &[
            ("STUB_CDO_GATE_RC", "66"),
            (
                "STUB_CDO_GATE_HOOK",
                "echo 'cdo-gate:   speed  VOID (66)'; echo 'cdo-gate: VOID'",
            ),
        ],
    );
    assert_eq!(code, Some(66), "{text}");
    assert!(text.contains("land: [cdo] VOID, exit 66 ("), "{text}");
    assert!(
        text.contains("land: VOID at cdo: re-run scripts/land; nothing pushed ("),
        "{text}"
    );
    assert_eq!(
        r.calls(),
        ["ci-steps all", "cdo-gate --skip-proven /cdo-ws"],
        "never pushed"
    );

    // Foreign 66s: FAILED, exit 1.
    for (var, hook) in [
        ("CI_STEPS", ""),
        (
            "CI_STEPS",
            "echo 'thread t panicked: VOID: host suspended 5 s'; echo \"  ci-steps: VOID at 'test'\"",
        ),
        (
            "CDO_GATE",
            "echo '  812 cdo-speed: VOID: host suspended 5 s (clock: +5 s)'",
        ),
    ] {
        r.reset_calls();
        let rc = format!("STUB_{var}_RC");
        let hk = format!("STUB_{var}_HOOK");
        let (code, text) = r.land(&["--push", "tools/tls-58-x"], &[(&rc, "66"), (&hk, hook)]);
        assert_eq!(code, Some(1), "{var} {hook:?}: {text}");
        assert!(text.contains("FAILED, exit 66 ("), "{text}");
        assert!(!text.contains("VOID at"), "{text}");
        assert!(
            !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
            "{text}"
        );
    }
}

/// A batch with a CHANGELOG-only conflict of additions merges (both entries
/// kept, master's first, a blank line between), prints the merge order and a
/// verdict per step, runs ci, mem-wait, then cdo-gate in that order, and
/// pushes nothing without `--push`. A red ci never reaches cdo-gate (the
/// incident behind the task); a mem-wait that runs out never reaches it
/// either; a red cdo-gate never pushes, even with `--push`; a PASS with
/// `--push` calls merge-and-push once, and its failure fails the run. A taken
/// landing name gets `-2`. Every step leaves a start and an end line in the
/// timing log, and a line in the run's `verdict` file.
///
/// Mutations: ci's stop on a failure dropped -> the red-ci run calls
/// cdo-gate; `if ((!push))` made always false -> the plain run pushes; the
/// mem-wait block removed -> the run that cannot get its memory gates on.
#[test]
fn land_gates_in_order_and_pushes_only_on_request() {
    let r = repo();
    let (code, text) = r.land(&["--dry-run", "tools/tls-58-x", "tools/tls-59-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("TLS-59: CHANGELOG.md conflicts: would keep both sides' entries"),
        "{text}"
    );
    assert!(
        r.calls().is_empty(),
        "a dry run gates nothing: {:?}",
        r.calls()
    );

    let (code, text) = r.land(&["tools/tls-58-x", "tools/tls-59-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    for line in [
        "land:   1. tools/tls-58-x (",
        "land:   2. tools/tls-59-x (",
        "land: [merge] ok",
        "land: [ci] ok",
        "land: [mem-wait] ok",
        "land: [cdo] ok",
        "land: PASS: landing/tls58+tls59 is gated",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert_eq!(
        r.calls(),
        ["ci-steps all", "cdo-gate --skip-proven /cdo-ws"]
    );
    assert_eq!(r.landing_branches(), ["landing/tls58+tls59"]);
    assert_eq!(
        r.git(&r.gate, &["log", "--format=%s", "-2"]),
        "landing: TLS-59\nlanding: TLS-58"
    );
    assert_eq!(
        std::fs::read_to_string(r.gate.join("CHANGELOG.md")).unwrap(),
        changelog(
            "### Added (TLS-58)\n\n- entry 58\n\n### Added (TLS-59)\n\n- entry 59\n\n",
            "- old"
        )
    );
    let verdicts: Vec<String> = std::fs::read_dir(r.root.join("logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path().join("verdict")).unwrap())
        .collect();
    assert_eq!(verdicts.len(), 1, "{verdicts:?}");
    let steps: Vec<String> = verdicts[0]
        .lines()
        .map(|l| l.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        steps,
        ["merge 0", "ci-path local", "ci 0", "mem-wait 0", "cdo 0"]
    );

    r.reset_calls();
    let (code, text) = r.land(
        &["tools/tls-58-x", "tools/tls-59-x"],
        &[("STUB_CI_STEPS_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at ci: cdo-gate not run"), "{text}");
    assert_eq!(r.calls(), ["ci-steps all"], "a red ci stops the run");
    assert!(
        r.landing_branches()
            .contains(&"landing/tls58+tls59-2".to_string()),
        "a taken name gets -2: {:?}",
        r.landing_branches()
    );

    r.reset_calls();
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[("LAND_MEM_MIN_GB", "999999"), ("LAND_MEM_TIMEOUT_S", "0")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("FAIL at mem-wait: cdo-gate not run"),
        "{text}"
    );
    assert_eq!(r.calls(), ["ci-steps all"], "no memory, no cdo-gate");

    r.reset_calls();
    // The gate's own verdict lines are shown under land's (the orchestrator's
    // wish after land's first real run): no need to open cdo.log.
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[
            ("STUB_CDO_GATE_RC", "1"),
            (
                "STUB_CDO_GATE_HOOK",
                "echo 'cdo-gate:   speed   FAIL   build CPU x1.36'; echo 'noise'; echo 'cdo-gate: FAIL'",
            ),
        ],
    );
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        r.calls(),
        ["ci-steps all", "cdo-gate --skip-proven /cdo-ws"],
        "a red cdo-gate never pushes"
    );
    assert!(text.contains("land: [cdo] FAILED, exit 1 ("), "{text}");
    assert!(
        text.contains(
            "land:   | cdo-gate:   speed   FAIL   build CPU x1.36\nland:   | cdo-gate: FAIL\n"
        ),
        "the gate's FAIL lines, in order, without its noise: {text}"
    );

    r.reset_calls();
    let (code, text) = r.land(
        &["--push", "tools/tls-59-x"],
        &[
            ("STUB_MERGE_AND_PUSH_RC", "1"),
            (
                "STUB_MERGE_AND_PUSH_HOOK",
                "echo 'merge-and-push: first'; echo 'merge-and-push: MASTER ALREADY HAS THE CODE'",
            ),
        ],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at push"), "{text}");
    assert!(
        text.contains("push.log\nmerge-and-push: MASTER ALREADY HAS THE CODE"),
        "{text}"
    );

    // merge-and-push leaves a background job behind (its speed-check warm-up);
    // the job must not hold the lock, or the next landing is refused (review
    // r2, Fable). The job lives until this test ends it (sol r1: no timer to
    // beat). merge-and-push is told the master the gates saw.
    struct Kill(PathBuf);
    impl Drop for Kill {
        fn drop(&mut self) {
            if let Some(pid) = std::fs::read_to_string(&self.0)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                // SAFETY: SIGKILL to the stub's background sleep, by its PID.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
    let holder = Kill(r.root.join("holder.pid"));
    let master = r.git(&r.main, &["rev-parse", "master"]);
    r.reset_calls();
    let hook = format!(
        "echo \"expect $MERGE_EXPECT_MASTER $MERGE_EXPECT_SOURCE\" >> \"$STUB_LOG\"; \
         sleep 600 >/dev/null 2>&1 & echo $! > '{}'",
        holder.0.display()
    );
    let (code, text) = r.land(
        &["--push", "tools/tls-59-x"],
        &[("STUB_MERGE_AND_PUSH_HOOK", &hook)],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        r.calls(),
        [
            "ci-steps all".to_string(),
            "cdo-gate --skip-proven /cdo-ws".to_string(),
            "merge-and-push landing/tls59-2".to_string(),
            format!(
                "expect {master} {}",
                r.git(&r.main, &["rev-parse", "landing/tls59-2"])
            ),
        ]
    );
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "the next landing right after: {text}");
    drop(holder);

    // Three lanes that each add a CHANGELOG entry at the same place: the dry
    // run builds each prediction on the resolved CHANGELOG, so it agrees with
    // the real run (sol r1).
    let entry = changelog("### Added (TLS-57)\n\n- entry 57\n\n", "- old");
    r.branch(
        "tools/tls-57-x",
        &[
            ("CHANGELOG.md", entry.as_bytes()),
            ("f57.txt", b"57".as_slice()),
        ],
    );
    let three = ["tools/tls-57-x", "tools/tls-58-x", "tools/tls-59-x"];
    let (code, text) = r.land(&[&["--dry-run"][..], &three].concat(), &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        text.matches("would keep both sides' entries").count(),
        2,
        "{text}"
    );
    let (code, text) = r.land(&three, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        std::fs::read_to_string(r.gate.join("CHANGELOG.md")).unwrap(),
        changelog(
            "### Added (TLS-57)\n\n- entry 57\n\n### Added (TLS-58)\n\n- entry 58\n\n\
             ### Added (TLS-59)\n\n- entry 59\n\n",
            "- old"
        )
    );

    let flow = std::fs::read_to_string(r.root.join("flow.jsonl")).unwrap();
    let mut open = std::collections::BTreeSet::new();
    for line in flow.lines() {
        let v: serde_json::Value = serde_json::from_str(line).expect(line);
        assert_eq!(v["step"], "land", "{line}");
        let key = format!("{} {}", v["run_id"], v["phase"]);
        match v["event"].as_str() {
            Some("start") => assert!(open.insert(key), "{line}"),
            Some("end") => assert!(v["rc"].is_i64() && open.remove(&key), "{line}"),
            _ => panic!("{line}"),
        }
    }
    assert!(open.is_empty(), "a step with no end: {open:?}");
}

/// ⟨TLS-105⟩ The mem-wait (LAND_MEM_TIMEOUT_S) counts awake time: a host
/// suspend does not use it up (review of TLS-104, Fable). The memory is never
/// enough (999999 GB) and the wait 40 s of awake time; the host "sleeps" 20 s
/// during land's first nap. land says so once (on the terminal and in
/// mem-wait.log), naps 15 s (the cap), 15 s, then the 10 s left, and gives up
/// at the first reading at or past 40 s of awake time.
///
/// ⟨TLS-129⟩ The test sets the whole timeline, so neither load nor when the
/// test thread runs can change it (sol r1). land runs from a folder of links
/// to the real scripts, first on PATH, with three stand-ins on one virtual
/// clock (`clock`: CLOCK_MONOTONIC in us, the suspended seconds):
/// `host-suspended` reports it; land's `sleep` records its argument, moves
/// the clock on by it (no real sleep) and, in the first nap, adds the 20 s
/// suspend; land's MemAvailable `awk` moves it on by `delay_s` (the loop's
/// own work, made certain). The test asserts what land slept and the awake
/// time it gave up at against the values this timeline gives.
///
/// ⟨TLS-129 r2⟩ Only land's own steps move the clock, so a land that stops
/// napping would poll forever, and nextest only warns about a slow test (sol
/// r2). The `awk` stand-in has a budget of 10 reads (land needs 4): the 11th
/// says so on stderr and reports ample memory, so land leaves the wait and the
/// test fails. A fourth stand-in, `timeout`, runs awake-clock's clock read
/// with no 5 s limit, so a starved host cannot turn a slow read into a
/// failed one (sol r2's note; the stand-in clock cannot hang).
/// Proof (2026-11-25): `awake_nap` removed from land -> both tests fail in
/// 9-12 s, no hang: this one on the budget ("poll budget (10 reads) used
/// up"), the 6 s one on its sleeps (it gives up within budget); restored,
/// green.
///
/// History: the old check, "gives up within 14 s of wall time after the
/// suspend" (a 2 s wait, a 10 s suspend written by the test thread), measured
/// the loop's work and the host's scheduling: it failed at host load 381
/// (14.58 s, TLS-127's task gate) and with a 3 s delay in each clock read
/// after the suspend, land unchanged (15.18 s, 2026-11-25). It is removed.
///
/// Mutation (2026-11-23): the mem-wait on wall time again (`awake_us` plus
/// `awake_slept` seconds) -> gave up 3.1 s after the suspend (red); restored,
/// green. Re-proved on the virtual clock, and the rest, in the next test.
#[test]
fn land_mem_wait_survives_a_host_suspend() {
    land_mem_wait_across_a_suspend(0, &[15, 15, 10], 40);
}

/// ⟨TLS-129⟩ The same wait with 6 s of loop work before each clock reading (a
/// loaded host): each nap is cut to the time left as of the reading before
/// it, so land gives up at the reading after the deadline, 6 s late (46 s):
/// the stated limit, from land's last reading, not a hard wake-up bound.
///
/// Proof (2026-11-25, sol r1), each break in land red in both tests, then
/// restored, green: the deadline shifted (`mem_timeout * 1000000 + 15000000`)
/// -> slept 15, 15, 15, 10 / 15, 15, 7; the mem-wait on wall time (`awake_us`
/// plus `awake_slept` seconds) -> slept 15, 5 / 15; a fixed 15 s sleep
/// (`awake_nap 15000000`) -> 15, 15, 15 / 15, 15; no 15 s cap (`awake_nap
/// $left_us`) -> 40 / 34.
#[test]
fn land_mem_wait_judges_its_naps_not_the_load() {
    land_mem_wait_across_a_suspend(6, &[15, 13], 46);
}

/// The body of the two tests above: a 40 s wait with `delay_s` seconds of loop
/// work before each reading; land must nap `naps_s` and give up at `gave_up_s`
/// of awake time.
fn land_mem_wait_across_a_suspend(delay_s: u64, naps_s: &[u64], gave_up_s: u64) {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    let bin = link_scripts(
        &r,
        &[
            "land",
            "changelog-merge",
            "cdo-slot",
            "awake-clock",
            "mem-floor",
            "gh-run",
            "gate-env",
        ],
    );
    // Stand-ins on the virtual clock `$d/clock` ("<monotonic us> <suspended
    // s>"). `sleep` and `awk` act only for land's own shell (its command line
    // names bin/land; cdo-slot's sleeps are real); `${PATH#*:}` drops `bin`
    // (first on PATH) to reach the real tool.
    let head = "d=$(dirname \"$0\")\nread m s <\"$d/clock\"\n\
                land() { case \"$(tr '\\0' ' ' </proc/$PPID/cmdline)\" in \
                */bin/land\\ *) return 0 ;; esac; return 1; }";
    for (name, body) in [
        (
            "host-suspended",
            "if [ \"${1:-}\" = --clocks ]; then echo \"$s $((m / 1000000 + s)) $m\"; \
             else echo \"$s\"; fi"
                .to_string(),
        ),
        (
            "sleep",
            "if land; then\n\
             echo \"$1\" >>\"$d/sleeps\"\n\
             [ -e \"$d/slept\" ] || { s=$((s + 20)); : >\"$d/slept\"; }\n\
             echo \"$((m + ${1%.*} * 1000000 + 1${1#*.} - 1000000)) $s\" >\"$d/clock\"\n\
             exit 0\nfi\n\
             PATH=${PATH#*:} exec sleep \"$@\""
                .to_string(),
        ),
        (
            "awk",
            format!(
                "case \"$*\" in *MemAvailable*) if land; then\n\
                 echo >>\"$d/reads\"\n\
                 if [ \"$(wc -l <\"$d/reads\")\" -gt 10 ]; then\n\
                 echo 'stand-in awk: poll budget (10 reads) used up' >&2\n\
                 echo 99999999999999; exit 0\nfi\n\
                 echo \"$((m + {delay_s} * 1000000)) $s\" >\"$d/clock\"\n\
                 fi ;; esac\n\
                 PATH=${{PATH#*:}} exec awk \"$@\""
            ),
        ),
        (
            "timeout",
            "if land; then shift 3; exec \"$@\"; fi\n\
             PATH=${PATH#*:} exec timeout \"$@\""
                .to_string(),
        ),
    ] {
        let stub = bin.join(name);
        std::fs::write(&stub, format!("#!/bin/sh\n{head}\n{body}\n")).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(bin.join("clock"), "1000000000 100\n").unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let (code, text) = run_out(r.land_cmd(
        &bin.join("land"),
        &["tools/tls-58-x"],
        &[
            ("LAND_MEM_MIN_GB", "999999"),
            ("LAND_MEM_TIMEOUT_S", "40"),
            ("PATH", &path),
        ],
    ));
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at mem-wait"), "{text}");
    let said = "land: mem-wait: the host slept 20 s during this wait: it goes on that much longer";
    assert_eq!(text.matches(said).count(), 1, "{text}");
    assert_eq!(
        text.matches("land: mem-wait: MemAvailable").count(),
        1,
        "{text}"
    );
    let logs: Vec<String> = std::fs::read_dir(r.root.join("logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path().join("mem-wait.log")).unwrap())
        .collect();
    assert!(
        logs.len() == 1 && logs[0].matches(said).count() == 1,
        "{logs:?}"
    );
    // What land slept ("S.UUUUUU" seconds) and the awake time it gave up at.
    let sleeps = std::fs::read_to_string(bin.join("sleeps")).unwrap_or_default();
    let want: Vec<String> = naps_s.iter().map(|s| format!("{s}.000000")).collect();
    assert_eq!(sleeps.lines().collect::<Vec<_>>(), want, "{logs:?}");
    let gave_up = format!("gave up after {} us of awake time:", gave_up_s * 1_000_000);
    assert!(logs[0].contains(&gave_up), "{gave_up}: {logs:?}");
    assert_eq!(r.calls(), ["ci-steps all"], "no memory, no cdo-gate");
}

/// A folder of links to the real scripts named in `with` (land's test copies:
/// a stand-in `host-suspended` beside them, or a script left out). ⟨TLS-330⟩ land asks the
/// cdo-gate and cdo-speed beside it about product code: stand-ins, as the real ones would
/// read the host's suspend log. Theirs is no product code, on a host that may time.
fn link_scripts(r: &Repo, with: &[&str]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = r.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = r.scripts();
    for f in with {
        std::os::unix::fs::symlink(real.join(f), bin.join(f)).unwrap();
    }
    for (name, asked, rc) in [
        ("cdo-gate", "--publishes-product", 3),
        ("cdo-speed", "--timed-host", 0),
    ] {
        // ⟨TLS-357⟩ cdo-speed's grammar answer is the real one's (it reads no host state).
        let body = format!(
            "#!/bin/sh\n[ \"$1\" = {asked} ] && exit {rc}\n\
             [ \"$1\" = --revision-grammar ] && exec python3 {:?} \"$@\"\nexit 99\n",
            real.join("cdo-speed")
        );
        std::fs::write(bin.join(name), body).unwrap();
        let exe = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(bin.join(name), exe).unwrap();
    }
    bin
}

/// ⟨TLS-105 review r1⟩ land loads scripts/awake-clock only for a run that waits
/// for memory (sol P1): `--help` and `--dry-run` work without it, and a run
/// that needs it says so before it does anything (no landing branch made).
///
/// Mutation (2026-11-23): the helper sourced at the top again (as in e0d333e8)
/// -> `--help` fails (red); restored, green.
#[test]
fn land_without_its_clock_helper_still_helps_and_predicts() {
    let r = repo();
    let bin = link_scripts(
        &r,
        &[
            "land",
            "changelog-merge",
            "cdo-slot",
            "mem-floor",
            "gh-run",
            "gate-env",
        ],
    );
    let land = bin.join("land");
    let (code, text) = run_out(r.land_cmd(&land, &["--help"], &[]));
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("usage: scripts/land"), "{text}");
    let (code, text) = run_out(r.land_cmd(&land, &["--dry-run", "tools/tls-58-x"], &[]));
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = run_out(r.land_cmd(&land, &["tools/tls-58-x"], &[("LAND_MEM_MIN_GB", "1")]));
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("awake-clock is missing"), "{text}");
    assert!(
        r.landing_branches().is_empty(),
        "{:?}",
        r.landing_branches()
    );
    assert!(r.calls().is_empty(), "{:?}", r.calls());
}

/// ⟨TLS-322⟩ land's mem-wait, on the local and on the GitHub path, needs the floor
/// free on the host AND in the container, at the default floor too: short in either,
/// cdo-gate never runs; with both at the floor the landing passes. `mem-floor` here
/// is the real one with the machine's files replaced (land refuses the test hooks).
#[test]
fn land_mem_wait_counts_host_and_container() {
    for gh in [false, true] {
        for (host_gib, container_gib, short) in [(20, 20, false), (19, 48, true), (60, 19, true)] {
            let r = repo();
            let w = r.root.join("wbin");
            std::fs::create_dir_all(&w).unwrap();
            let at = |f: &str| w.join(f);
            std::fs::write(
                at("meminfo"),
                format!("MemAvailable: {} kB\n", host_gib << 20),
            )
            .unwrap();
            std::fs::write(at("memory.max"), format!("{}\n", 48u64 << 30)).unwrap();
            std::fs::write(
                at("memory.stat"),
                format!(
                    "anon {}\nshmem 0\nkernel 0\n",
                    (48u64 - container_gib) << 30
                ),
            )
            .unwrap();
            std::fs::write(
                at("mem-floor"),
                format!(
                    "source '{}/scripts/mem-floor'\ncgroup_dir='{w}'\n\
                     CDO_GATE_MEMINFO='{w}/meminfo'\n",
                    env!("CARGO_MANIFEST_DIR"),
                    w = w.display()
                ),
            )
            .unwrap();
            let land = wrapped_land(&r, "");
            let mem = [("LAND_MEM_MIN_GB", ""), ("LAND_MEM_TIMEOUT_S", "0")];
            let (code, text) = if gh {
                r.gh_answers(GH_LIST, &[GH_GREEN]);
                let env = r.gh_env(&mem);
                let env: Vec<_> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                run_out(r.land_cmd(&land, &["--gh-ci", "tools/tls-58-x"], &env))
            } else {
                run_out(r.land_cmd(&land, &["tools/tls-58-x"], &mem))
            };
            let case = format!("gh {gh}, host {host_gib}, container {container_gib}: {text}");
            assert_eq!(code, Some(i32::from(short)), "{case}");
            assert_eq!(text.contains("FAIL at mem-wait"), short, "{case}");
            let gated = r.calls().iter().any(|c| c.starts_with("cdo-gate"));
            assert_eq!(gated, !short, "{case} {:?}", r.calls());
        }
    }
}

/// A command's (exit, stdout + stderr).
fn run_out(mut cmd: std::process::Command) -> (Option<i32>, String) {
    let out = cmd.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code(), text)
}

/// What the gates ran on must be what merge-and-push lands (review r1,
/// Fable H1/H2). If, while the gates run, the gate worktree leaves the
/// landing commit (a second run, a hand checkout) or master moves (a side
/// merge), the run stops before cdo-gate and pushes nothing, even with
/// `--push`. A second run on a worktree a first one holds is refused at once.
///
/// Mutations: drop the master check from `recheck` -> the moved-master run
/// pushes; drop the HEAD check -> the moved-worktree run goes on to cdo-gate;
/// drop the lock -> the second run is not refused.
#[test]
fn land_pushes_only_the_tree_its_gates_saw() {
    let r = repo();
    let side = format!(
        "git -C '{}' commit -q --allow-empty -m side",
        r.main.display()
    );
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[("STUB_CI_STEPS_HOOK", &side)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("master moved during the gates"), "{text}");
    assert_eq!(r.calls(), ["ci-steps all"], "nothing after the move");

    let r = repo();
    let away = format!("git -C '{}' switch -q --detach master", r.gate.display());
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[("STUB_CI_STEPS_HOOK", &away)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("moved off the landing commit"), "{text}");
    assert_eq!(r.calls(), ["ci-steps all"], "nothing after the move");
    // ⟨TLS-299 TB4⟩ No `all ... land` record: it is written only after `recheck ci`.
    let records: Vec<_> = std::fs::read_dir(r.main.join(".git/gate-passed"))
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(records.is_empty(), "a record after the move: {records:?}");

    let r = repo();
    // Another session holds the CDO slot (TLS-60): land waits for it, and with
    // a limit gives up before it changes anything.
    // Bound to a child this test owns, so the slot ends with it however the
    // test ends.
    struct Owned(std::process::Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let anchor = Owned(
        crate::cdo_slot::owned(std::process::Command::new("sleep").arg("600"))
            .spawn()
            .unwrap(),
    );
    let pid = anchor.0.id().to_string();
    let other = r.slot(
        "other",
        &["acquire", "engine", "a CDO measure", "--bind", &pid],
    );
    assert_eq!(other.0, Some(0), "{}", other.1);
    let (code, text) = r.land(&["tools/tls-58-x"], &[("LAND_SLOT_TIMEOUT_S", "2")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("waiting: held by engine (a CDO measure)"),
        "{text}"
    );
    assert!(text.contains("the CDO slot was not taken"), "{text}");
    assert!(r.calls().is_empty() && r.landing_branches().is_empty());
    assert_eq!(r.slot("other", &["release"]).0, Some(0));
    drop(anchor);

    // A tag with the landing name would win over the branch when
    // merge-and-push merges the name unqualified: the name counts as taken
    // (sol r1).
    git::run(&r.main, &["tag", "landing/tls58", "tools/tls-60-bad"]);
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(r.landing_branches(), ["landing/tls58-2"]);
    // A branch under the name (`landing/foo/child`) blocks `landing/foo` too
    // (sol r2): it is skipped, not tried and failed after the merges.
    git::run(&r.main, &["branch", "landing/foo/child", "master"]);
    let (code, text) = r.land(&["--name", "foo", "tools/tls-59-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("landing branch: landing/foo-2"), "{text}");
}

/// ⟨TLS-229⟩ Only after a successful `--push`, land deletes the target/ of the
/// landed branch's worktree (scripts/prune-worktrees --reclaim-targets), never
/// its sources. A gated run without --push keeps it, and so does a push whose
/// merge-and-push failed after it merged; a reclaim that fails (a target/ it
/// cannot delete) is a warning, and the landing still passes.
///
/// Proofs: /work/.al-sem/tools-notes/tls229/proofs.md.
#[test]
fn land_push_reclaims_the_landed_worktrees_target() {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    // target/ is ignored build output, as in the real repo (reclaim skips a
    // target/ git sees as changed); every worktree shares this exclude file.
    // (Still excluding the fixture's `tree-sitter-al` link, TLS-299.)
    std::fs::write(
        r.main.join(".git/info/exclude"),
        "/target/\ntree-sitter-al\n",
    )
    .unwrap();
    let add_wt = |name: &str, branch: &str| {
        let wt = r.root.join(name);
        git::run(
            &r.main,
            &["worktree", "add", "-q", wt.to_str().unwrap(), branch],
        );
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        std::fs::write(wt.join("target/debug/big"), "x").unwrap();
        // ⟨TLS-308⟩ A cargo profile's shape: reclaim resets profiles only.
        std::fs::create_dir_all(wt.join("target/debug/.fingerprint")).unwrap();
        std::fs::write(wt.join("target/debug/.cargo-lock"), "").unwrap();
        wt
    };
    let wt58 = add_wt("wt58", "tools/tls-58-x");
    // merge-and-push's stub lands the branch on master and pushes it, as the real one
    // does: prune-worktrees asks whether origin's master holds the branch.
    let ff = [(
        "STUB_MERGE_AND_PUSH_HOOK",
        "git merge -q --ff-only \"$1\" && git push -q origin master",
    )];

    let (code, text) = r.land(&["tools/tls-58-x"], &ff);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        wt58.join("target/debug/big").exists(),
        "no --push, no reclaim: {text}"
    );
    // merge-and-push merged, then failed (its task gate, its push): no reclaim.
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[ff[0], ("STUB_MERGE_AND_PUSH_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at push"), "{text}");
    assert!(
        wt58.join("target/debug/big").exists(),
        "a failed push, no reclaim: {text}"
    );

    let wt59 = add_wt("wt59", "tools/tls-59-x");
    let (code, text) = r.land(&["--push", "tools/tls-59-x"], &ff);
    assert_eq!(code, Some(0), "{text}");
    // ⟨TLS-246⟩ The reclaim ran the main checkout's copy (the fixture's
    // hermetic one), so the host's processes never reach it.
    let logs = text
        .lines()
        .find_map(|l| l.strip_prefix("land: logs in "))
        .unwrap_or_else(|| panic!("{text}"));
    let reclaim = std::fs::read_to_string(Path::new(logs).join("reclaim.log")).unwrap();
    assert!(
        reclaim.contains("TEST HOOK: PRUNE_WORKTREES_TEST_PIDS="),
        "not the main checkout's prune-worktrees: {reclaim}"
    );
    assert!(
        text.contains("land: reclaim: prune-worktrees: 1 will be reclaimed"),
        "{text}\nreclaim.log:\n{reclaim}"
    );
    // ⟨TLS-308⟩ The output goes; target/ itself stays (a reset, never a delete).
    assert!(!wt59.join("target/debug/big").exists(), "{text}");
    assert!(wt59.join("target/debug/.cargo-lock").exists(), "{text}");
    assert!(wt59.join("f59.txt").exists(), "sources kept");

    r.branch("tools/tls-61-y", &[("f61.txt", b"61")]);
    let wt61 = add_wt("wt61", "tools/tls-61-y");
    let locked = wt61.join("target/debug");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (code, text) = r.land(&["--push", "tools/tls-61-y"], &ff);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        code,
        Some(0),
        "a failed reclaim never fails the landing: {text}"
    );
    assert!(
        text.contains("land: warning: reclaiming the landed worktrees' target/ failed"),
        "{text}"
    );
    assert!(text.contains("landed on master"), "{text}");
}

/// TLS-60: land holds the CDO slot from its start to its end. While its ci
/// runs, another session sees the slot held by land and the cdo-slot-guard hook
/// refuses that session's `scripts/cdo-gate` (TLS-89: land's hold is untimed,
/// so a `cargo test` would pass; only cdo-speed's timing inside it is timed);
/// the cdo-gate land runs shares the hold (its acquire answers "already yours",
/// exit 4); after the run the slot is free again.
///
/// Mutations: land without its acquire -> the other session sees `free` and
/// its `scripts/cdo-gate` passes the hook; land without the token export -> the
/// nested acquire waits on land's own hold.
#[test]
fn land_holds_the_cdo_slot_from_start_to_end() {
    let r = repo();
    let slot = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/cdo-slot");
    // ⟨TLS-344⟩ The guard from a repository where it is origin/master's own copy.
    let guard = crate::cdo_slot::guard_path().display().to_string();
    // ⟨TLS-325⟩ The stub gates start the real slot and guard: they state the container.
    let size = format!(
        "export CDO_GATE_CGROUP='{}';",
        crate::clean_env::NO_HOST_CGROUP
    );
    let ci = format!(
        "{size} CLAUDE_CODE_SESSION_ID=other CDO_SLOT_TOKEN= bash {slot} status >> \"$STUB_LOG\" 2>&1; \
         printf '%s' '{{\"tool_name\":\"Bash\",\"session_id\":\"other\",\
         \"tool_input\":{{\"command\":\"scripts/cdo-gate /ws\"}}}}' \
         | {guard} 2>\"$STUB_LOG.guard\"; echo \"guard $? $(grep -c \
         'the CDO slot is held by land.*Not run: scripts/cdo-gate' \"$STUB_LOG.guard\")\" >> \"$STUB_LOG\""
    );
    let cdo = format!(
        // No session id: only land's exported token can make it "yours" (a
        // land started outside Claude, by cron, has no session).
        "{size} CLAUDE_CODE_SESSION_ID= bash {slot} acquire cdo-gate nested --wait --timeout 3 >/dev/null 2>&1; \
         echo \"nested $?\" >> \"$STUB_LOG\""
    );
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[("STUB_CI_STEPS_HOOK", &ci), ("STUB_CDO_GATE_HOOK", &cdo)],
    );
    assert_eq!(code, Some(0), "{text}");
    let calls = r.calls();
    assert_eq!(calls.len(), 5, "{calls:?}");
    assert_eq!(calls[0], "ci-steps all");
    assert!(
        calls[1].starts_with("held by land (landing tools/tls-58-x) since "),
        "{calls:?}"
    );
    assert!(
        calls[1].contains("session land-test, for PID "),
        "bound to the land run: {calls:?}"
    );
    // ⟨TLS-344⟩ Refused for land's hold and the cdo-gate run, not by the copy check.
    assert_eq!(calls[2], "guard 2 1", "the hook refuses the other session");
    assert_eq!(calls[3], "cdo-gate --skip-proven /cdo-ws");
    assert_eq!(
        calls[4], "nested 4",
        "the nested acquire shares land's hold"
    );
    let (code, text) = r.slot("other", &["status"]);
    assert_eq!((code, text.trim()), (Some(0), "free"));
}

/// Review r1 (sol): land needs the slot to itself, and only the slot decides
/// who gates. A slot its own session already holds by hand (which it would
/// share) is refused before anything changes: two lands could otherwise run
/// on one worktree. A cdo-gate process seen while land waits for memory (one
/// queued behind this very landing) no longer holds land up.
///
/// Mutations: land accepting a shared hold (exit 4) -> the run goes on; the
/// mem-wait's process check restored -> the run gives up at mem-wait.
#[test]
fn land_needs_the_slot_to_itself_and_waits_only_for_memory() {
    let r = repo();
    let (code, text) = r.slot("land-test", &["acquire", "tools", "by hand"]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("land needs it to itself"), "{text}");
    assert!(r.calls().is_empty() && r.landing_branches().is_empty());
    assert_eq!(r.slot("land-test", &["release"]).0, Some(0));

    // A process whose command line is `bash <dir>/scripts/cdo-gate`.
    let fake = r.root.join("other/scripts");
    std::fs::create_dir_all(&fake).unwrap();
    // No `exec`: the bash process keeps the command line `bash <dir>/scripts/
    // cdo-gate` (review r2, sol). Its own process group, which the guard ends
    // whole (bash and its `sleep`), with no output shared with the test.
    std::fs::write(fake.join("cdo-gate"), "sleep 60\n").unwrap();
    struct Group(std::process::Child);
    impl Drop for Group {
        fn drop(&mut self) {
            // SAFETY: SIGKILL to the process group this test created.
            unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }
    use std::os::unix::process::CommandExt;
    let gate = Group(
        crate::cdo_slot::owned(&mut crate::clean_env::command("bash"))
            .arg(fake.join("cdo-gate"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap(),
    );
    // Ready: the process's command line names the gate.
    let cmdline = format!("/proc/{}/cmdline", gate.0.id());
    let start = std::time::Instant::now();
    while !std::fs::read_to_string(&cmdline).is_ok_and(|s| s.contains("scripts/cdo-gate")) {
        assert!(
            start.elapsed().as_secs() < 10,
            "the fake gate never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[("LAND_MEM_MIN_GB", "1"), ("LAND_MEM_TIMEOUT_S", "0")],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        r.calls(),
        ["ci-steps all", "cdo-gate --skip-proven /cdo-ws"]
    );
}

/// ⟨TLS-325⟩ The commit of a CHANGELOG conflict runs the hook, whose goldens may be NOT
/// RUN (the CDO slot allowed no local build): land says so, its verdict is NOT RUN and
/// not FAILED, and a re-run is enough, unless fmt failed on the same commit. Any other
/// hook failure keeps its words. The same exit (69) from its own `ci-steps all`: NOT RUN.
#[test]
fn land_says_when_a_merges_goldens_were_not_run() {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    let hook = r.main.join("scripts/git-hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        r.main.join(".git/info/exclude"),
        "tree-sitter-al\nscripts/git-hooks/\n",
    )
    .unwrap();
    let not_run = "pre-commit: goldens NOT RUN, commit refused: the CDO slot";
    let fmt = "pre-commit: cargo fmt --check FAILED (CI's first step)";
    let rerun = "its goldens were not run, because the CDO slot allowed no local build; nothing \
                 pushed; run land again when it does";
    let failed = ("\nland: [merge] FAILED, exit 1 (", "merge 1 ");
    // The saved verdict has a row that starts with `row`, of this run alone.
    let logs = r.root.join("logs");
    let saved = |row: &str| {
        let v = r.verdict();
        assert!(v.lines().any(|l| l.starts_with(row)), "{row}: {v}");
        std::fs::remove_dir_all(&logs).unwrap();
    };
    for (says, (verdict, row), want, absent) in [
        (
            vec![not_run],
            ("\nland: [merge] NOT RUN, exit 69 (", "merge 69 "),
            rerun,
            "FAILED",
        ),
        (
            vec![fmt, not_run],
            failed,
            "and cargo fmt --check FAILED on it, which a re-run does not fix",
            "[merge] NOT RUN",
        ),
        (
            vec![fmt],
            failed,
            "committing the 'tools/tls-59-x' merge failed (see",
            "goldens were not run",
        ),
    ] {
        let body: String = says.iter().map(|l| format!("echo \"{l}\" >&2\n")).collect();
        std::fs::write(&hook, format!("#!/bin/sh\n{body}exit 1\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (code, text) = r.land(&["tools/tls-58-x", "tools/tls-59-x"], &[]);
        assert_eq!(code, Some(1), "{text}");
        assert!(
            text.contains(verdict) && text.contains(want) && !text.contains(absent),
            "{says:?}: {text}"
        );
        saved(row);
        assert!(r.calls().is_empty(), "{:?}", r.calls());
    }
    let (code, text) = r.land(&["tools/tls-58-x"], &[("STUB_CI_STEPS_RC", "69")]);
    assert_eq!(code, Some(1), "{text}");
    saved("ci 69 ");
    assert!(
        text.contains("\nland: [ci] NOT RUN, exit 69 (")
            && text.contains("NOT RUN at ci: the CDO slot allowed no local build (see ")
            && !text.contains("FAIL"),
        "{text}"
    );
    assert_eq!(r.calls(), ["ci-steps all"], "{text}");
}

/// Every refusal leaves nothing behind. A conflict outside CHANGELOG.md: the
/// dry run predicts it (exit 1) and moves no ref, HEAD or file; the real run
/// stops with the conflicting path, makes no landing branch, leaves the
/// worktree clean and gates nothing. A CHANGELOG conflict that is not
/// additions on both sides (a line both sides reworded; a side that deleted
/// the file; content `git merge-file` cannot merge) is refused the same way,
/// in the dry run and the real run alike. Then: master as a branch, an
/// unknown branch, a branch given twice, a dirty worktree, a master behind
/// origin/master, a branch already in master (exit 1), and `--push` with
/// `--dry-run` or a LAND_MEM_MIN_GB that is no number (exit 2).
///
/// Mutations: create `landing/<name>` before the merges -> the refused run
/// leaves a branch; the additions-only rule dropped (base part ignored) ->
/// the reworded line merges; the dry run's stage check dropped -> it says
/// a deleted CHANGELOG would merge.
#[test]
fn land_refuses_and_leaves_nothing_behind() {
    let r = repo();
    let before = r.refs();
    let head = r.git(&r.gate, &["rev-parse", "HEAD"]);
    let (code, text) = r.land(&["--dry-run", "tools/tls-60-bad"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("TLS-60: REFUSE: conflicts in a.txt"),
        "{text}"
    );
    assert_eq!(r.refs(), before, "a dry run moves no ref");
    assert_eq!(r.git(&r.gate, &["rev-parse", "HEAD"]), head);
    assert_eq!(r.git(&r.gate, &["status", "--porcelain"]), "");

    let refused = |branch: &str, dry: &str, real: &str| {
        let (code, text) = r.land(&["--dry-run", branch], &[]);
        assert_eq!(code, Some(1), "dry {branch}: {text}");
        assert!(text.contains(dry), "dry {branch}: {text}");
        let (code, text) = r.land(&[branch], &[]);
        assert_eq!(code, Some(1), "{branch}: {text}");
        assert!(text.contains(real), "{branch}: {text}");
        assert!(
            text.contains("no landing branch was made"),
            "{branch}: {text}"
        );
        assert!(
            r.landing_branches().is_empty(),
            "{:?}",
            r.landing_branches()
        );
        assert_eq!(r.git(&r.gate, &["status", "--porcelain"]), "", "{branch}");
        assert!(r.calls().is_empty(), "{branch}: {:?}", r.calls());
    };
    refused(
        "tools/tls-60-bad",
        "REFUSE: conflicts in a.txt",
        "conflicts in: a.txt",
    );

    // CHANGELOG cases: master rewords `- old`; one branch rewords it too, one
    // deletes the file, one writes content git cannot merge as text.
    r.branch(
        "tools/tls-61-reword",
        &[("CHANGELOG.md", changelog("", "- old, branch").as_bytes())],
    );
    git::run(&r.main, &["switch", "-qc", "tools/tls-62-del", "master"]);
    git::run(&r.main, &["rm", "-q", "CHANGELOG.md"]);
    git::run(&r.main, &["commit", "-qm", "delete"]);
    git::run(&r.main, &["switch", "-q", "master"]);
    r.branch(
        "tools/tls-63-bin",
        &[("CHANGELOG.md", b"# Changelog\0binary\n")],
    );
    std::fs::write(r.main.join("CHANGELOG.md"), changelog("", "- old, master")).unwrap();
    git::run(&r.main, &["commit", "-qam", "master rewords"]);
    git::run(&r.gate, &["switch", "-q", "--detach", "master"]);
    let line = "changes a line both sides had";
    refused("tools/tls-61-reword", line, line);
    refused(
        "tools/tls-62-del",
        "CHANGELOG.md is missing on one side",
        "CHANGELOG.md is missing on one side",
    );
    let bin = "cannot merge CHANGELOG.md";
    refused("tools/tls-63-bin", bin, bin);

    for (args, says) in [
        (&["master"][..], "master is not a branch to land"),
        (&["nope"], "no local branch 'nope'"),
        (&["tools/tls-58-x", "tools/tls-58-x"], "given twice"),
    ] {
        let (code, text) = r.land(args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(text.contains(says), "{args:?}: {text}");
    }
    std::fs::write(r.gate.join("dirt"), "x").unwrap();
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is not clean"), "{text}");
    std::fs::remove_file(r.gate.join("dirt")).unwrap();

    let ahead = r.git(&r.main, &["rev-parse", "tools/tls-60-bad"]);
    git::run(
        &r.main,
        &["update-ref", "refs/remotes/origin/master", &ahead],
    );
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is behind (or off) origin/master"), "{text}");
    git::run(&r.main, &["update-ref", "-d", "refs/remotes/origin/master"]);

    // ⟨TLS-330⟩ A dry run of a pushing run reads origin itself; it merges and pushes nothing,
    // runs no gate and takes no slot.
    let origin = r.root.join("origin.git");
    git::run(&r.main, &["push", "-q", origin.to_str().unwrap(), "master"]);
    let state = || {
        [
            r.refs(),
            r.git(&origin, &["for-each-ref"]),
            r.git(&r.main, &["status", "--porcelain"]),
            r.git(&r.gate, &["rev-parse", "HEAD"]),
            r.git(&r.gate, &["status", "--porcelain"]),
        ]
    };
    // (The refused runs above left files there.)
    let files = |dir: &str| {
        let list = std::fs::read_dir(r.root.join(dir)).into_iter().flatten();
        let mut names: Vec<_> = list.map(|f| f.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let (before, kept) = (state(), (files("slot"), files("logs")));
    for args in [
        ["--push", "--dry-run", "tools/tls-58-x"],
        ["--dry-run", "--push", "tools/tls-58-x"],
    ] {
        let (code, text) = r.land(&args, &[]);
        assert_eq!(code, Some(0), "{text}");
        assert!(text.contains("DRY RUN: a real run would"), "{text}");
        assert!(!text.contains("judged against"), "{text}");
        assert_eq!(state(), before, "{text}");
        assert!(r.calls().is_empty(), "{:?}", r.calls());
        assert_eq!((files("slot"), files("logs")), kept, "{text}");
    }
    // Not a number, octal-looking (`08` is no bash number, `035` is 29), or a
    // CDO_WS cdo-gate would read as an option and exit 0 with nothing gated.
    for env in [
        ("LAND_MEM_MIN_GB", "3.5"),
        ("LAND_MEM_MIN_GB", "08"),
        ("LAND_MEM_TIMEOUT_S", "035"),
        ("CDO_WS", "--help"),
        ("CDO_WS", "relative/ws"),
    ] {
        let (code, text) = r.land(&["tools/tls-58-x"], &[env]);
        assert_eq!(code, Some(2), "{env:?}: {text}");
    }

    git::run(&r.main, &["merge", "-q", "--no-edit", "tools/tls-58-x"]);
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is already in master"), "{text}");
    assert!(
        r.calls().is_empty(),
        "no refusal gated anything: {:?}",
        r.calls()
    );
}

/// ⟨TLS-113⟩ `--no-speed=<reason>`: cdo-gate gets `--no-speed` on its command
/// line, the reason is printed, heads cdo.log, is in the verdict and in the
/// PASS line, and no step sees CDO_GATE_NO_SPEED. Each bad reason is a usage
/// error (exit 2) with its own message before anything runs: a bare
/// `--no-speed` (the spelling that let a forgotten reason swallow a branch),
/// an empty, blank or option-like reason, one given twice, one with a control
/// character, one naming an existing path or a branch. CDO_GATE_NO_SPEED in
/// land's own environment is refused (exit 2), even empty: an exported
/// variable reached every step of ENG-159's landing and failed `ci-steps
/// agentflow`. A declared test hook (ci-steps', cdo-speed's) is refused the
/// same way, and no step runs a BASH_ENV or ENV startup file (review r1, sol).
///
/// Discrimination proofs (2026-11-21, each break made with Edit in
/// scripts/land, `cargo test --test tooling land_script::land_no_speed`, reverted):
/// - the CDO_GATE_NO_SPEED refusal removed -> FAILED (the run with it set
///   exited 0 and gated); reverted -> passed.
/// - the reason check removed -> FAILED (an empty reason exited 0); reverted
///   -> passed.
/// - `"${cdo_flags[@]}"` dropped from the cdo-gate call -> FAILED (calls read
///   `cdo-gate /cdo-ws`); reverted -> passed.
/// - the verdict line removed -> FAILED (no `cdo no-speed:` line); reverted
///   -> passed.
/// - (r2) the branch check removed -> FAILED (the branch taken for a reason
///   exited 0); reverted -> passed.
/// - (r2) the twice check removed -> FAILED; the control-character check
///   removed -> FAILED; the path check removed -> FAILED; each reverted ->
///   passed.
/// - (r2) the test-hook refusal removed -> FAILED (CI_STEPS_PERF_BOUNDS_BIN
///   exited 0); reverted -> passed.
/// - (r2) `unset BASH_ENV ENV` removed -> FAILED (the steps logged `startup`
///   lines); reverted -> passed.
/// - (r3) the build-override refusal removed -> FAILED (the
///   CARGO_PROFILE_RELEASE_FAST_DEBUG_ASSERTIONS run exited 0); reverted ->
///   passed.
/// - (r4) the engine-seam refusal removed -> FAILED (the ALSEM_TEST_WORKERS
///   run exited 0); reverted -> passed.
#[test]
fn land_no_speed_takes_a_reason_and_passes_the_flag() {
    let r = repo();
    let why = "owner-approved: ENG-159 speed skip";
    let reason: &str = &format!("--no-speed={why}");
    let a_path: &str = &format!("--no-speed={}", r.root.display());
    for (args, says) in [
        (
            &["--no-speed", why, "tools/tls-58-x"][..],
            "--no-speed needs a reason: --no-speed=<reason>",
        ),
        (&["--no-speed=", "tools/tls-58-x"], "needs a reason"),
        (&["--no-speed=  ", "tools/tls-58-x"], "needs a reason"),
        (&["--no-speed=--push", "tools/tls-58-x"], "needs a reason"),
        (
            &[reason, "--no-speed=other", "tools/tls-58-x"],
            "--no-speed given twice",
        ),
        (
            &["--no-speed=a\rb", "tools/tls-58-x"],
            "the reason has a control character",
        ),
        (
            &["--no-speed=a\nb", "tools/tls-58-x"],
            "the reason has a control character",
        ),
        (
            &[a_path, "tools/tls-58-x"],
            "names an existing path, not a reason",
        ),
        (
            &["--no-speed=tools/tls-58-x", "tools/tls-59-x"],
            "'tools/tls-58-x' names a branch, not a reason",
        ),
    ] {
        let (code, text) = r.land(args, &[]);
        assert_eq!(code, Some(2), "{args:?}: {text}");
        assert!(text.contains(says), "{args:?}: {says}: {text}");
    }
    for env in [("CDO_GATE_NO_SPEED", "1"), ("CDO_GATE_NO_SPEED", "")] {
        let (code, text) = r.land(&[reason, "tools/tls-58-x"], &[env]);
        assert_eq!(code, Some(2), "{env:?}: {text}");
        assert!(text.contains("CDO_GATE_NO_SPEED is set"), "{env:?}: {text}");
    }
    for env in [
        ("CI_STEPS_PERF_BOUNDS_BIN", "/bin/true"),
        ("CDO_SPEED_PERF", "/bin/true"),
        // TLS-164: the instruction count's perf limits, and the awake clock's
        // declared stand-in (scripts/awake-clock).
        ("CDO_SPEED_INSTR_ATTACH_S", "1"),
        ("CDO_SPEED_INSTR_STOP_S", "1"),
        ("CDO_AWAKE_TEST_CLOCK_FILE", "/tmp/x"),
        // TLS-178: cdo-slot's keeper hook. clean_env sets it and land_cmd
        // removes it before this list, so only this case passes it. Proof
        // (2026-12-03): drop land_cmd's env_remove -> the `r.land` tests exit 2.
        ("CDO_SLOT_TEST_KEEPER_OWNER", "1.1"),
        // TLS-246: the reclaim's pid hook comes only from a fixture's own
        // prune-worktrees, never from land's environment (empty is still set).
        ("PRUNE_WORKTREES_TEST_PIDS", ""),
        // TLS-349: the copy check's git timeout seam (cdo-slot's `# test-hooks:` line).
        ("CDO_SLOT_TEST_GIT_TIMEOUT_S", "1"),
        // TLS-349: the copy check's extra real folder (same line): a landing never names one.
        ("CDO_SLOT_TEST_REAL_DIR", "/tmp/x"),
    ] {
        let (code, text) = r.land(&["tools/tls-58-x"], &[env]);
        assert_eq!(code, Some(2), "{env:?}: {text}");
        assert!(
            text.contains(&format!(
                "test hooks are set, which no real landing may pass to its gates: {}",
                env.0
            )),
            "{env:?}: {text}"
        );
    }
    // (r2, sol) Build-shape overrides: one would compile perf_bounds' timing
    // tests out, or build another tree than the gates think.
    for env in [
        ("CARGO_PROFILE_RELEASE_FAST_DEBUG_ASSERTIONS", "true"),
        // ⟨TLS-332⟩ CARGO_BUILD_JOBS is let through; a name that only starts like it is not.
        ("CARGO_BUILD_TARGET", "x86_64-unknown-linux-gnu"),
        ("CARGO_BUILD_JOBS_X", "4"),
        ("RUSTFLAGS", "-Cdebug-assertions"),
        ("RUSTDOCFLAGS", "x"),
        ("CARGO_ENCODED_RUSTFLAGS", "x"),
        ("CARGO_TARGET_DIR", "/tmp/elsewhere"),
    ] {
        let (code, text) = r.land(&["tools/tls-58-x"], &[env]);
        assert_eq!(code, Some(2), "{env:?}: {text}");
        assert!(
            text.contains(&format!(
                "build overrides are set, which no landing may pass to its builds: {}",
                env.0
            )),
            "{env:?}: {text}"
        );
    }
    // (r4) The engine's own test seams, read in Rust by the suite ci-steps runs.
    for env in [
        ("ALSEM_TEST_WORKERS", "1"),
        ("ALSEM_TEST_WORKER_DIES", "1"),
        ("ALSEM_BATCH_CLAIMS", "/tmp/claims"),
    ] {
        let (code, text) = r.land(&["tools/tls-58-x"], &[env]);
        assert_eq!(code, Some(2), "{env:?}: {text}");
        assert!(
            text.contains(&format!(
                "engine test seams are set, which no landing may pass to its gates: {}",
                env.0
            )),
            "{env:?}: {text}"
        );
    }
    assert!(
        r.calls().is_empty(),
        "a refusal gates nothing: {:?}",
        r.calls()
    );

    // ⟨TLS-330⟩ No product code: that never lands with --no-speed alone.
    r.branch("tools/tls-61-docs", &[("docs/n.md", b"x\n")]);
    let (code, text) = r.land(&["--dry-run", reason, "tools/tls-61-docs"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("; cdo-gate --no-speed --skip-proven /"),
        "{text}"
    );

    // Each stub logs whether it sees the variable: no step may. A startup
    // file logs every bash but land's own (its bash ran it before line 1).
    let seen = "echo \"env ${CDO_GATE_NO_SPEED-unset}\" >> \"$STUB_LOG\"";
    let startup = r.root.join("startup.sh");
    std::fs::write(
        &startup,
        "case \"$0\" in */land) ;; *) echo \"startup $0\" >> \"$STUB_LOG\" ;; esac\n",
    )
    .unwrap();
    let startup = startup.to_str().unwrap();
    let (code, text) = r.land(
        &[reason, "tools/tls-61-docs"],
        &[
            ("STUB_CI_STEPS_HOOK", seen),
            ("STUB_CDO_GATE_HOOK", seen),
            ("BASH_ENV", startup),
            ("ENV", startup),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        r.calls(),
        [
            "ci-steps all",
            "env unset",
            "cdo-gate --no-speed --skip-proven /cdo-ws",
            "env unset"
        ]
    );
    assert!(
        text.contains(&format!(
            "land: cdo-gate runs with --no-speed (SPEED AND MEMORY NOT CHECKED): {why}"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "land: PASS (cdo-gate --no-speed: {why}): landing/tls61 is gated"
        )),
        "{text}"
    );
    let run = std::fs::read_dir(r.root.join("logs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let verdict = std::fs::read_to_string(run.join("verdict")).unwrap();
    assert!(
        verdict.contains(&format!("\ncdo no-speed: {why}\n")),
        "{verdict}"
    );
    let cdo_log = std::fs::read_to_string(run.join("cdo.log")).unwrap();
    assert!(
        cdo_log.starts_with(&format!("land: cdo-gate --no-speed: {why}\n")),
        "{cdo_log}"
    );
}

/// ⟨TLS-332⟩ land, cdo-gate (its `--env-class` answer) and cdo-speed (`build_overrides`)
/// accept every variable `.kraken/project.yaml` sets for the whole container, read from that
/// file (but TREE_SITTER_AL_PATH, which the fixture sets), so a new one there that a script
/// refuses fails here and not at the first landing: CARGO_BUILD_JOBS=4 stopped every
/// landing on the Snapdragon. land says the number and both gates get it. A value that is no
/// plain count is refused, before anything runs.
///
/// Proofs: /work/.al-sem/tools-notes/tls332/proofs.md.
#[test]
fn land_accepts_the_containers_own_environment() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let yaml = std::fs::read_to_string(root.join(".kraken/project.yaml")).unwrap();
    let yaml: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
    let set: Vec<(&str, &str)> = yaml["env"]
        .as_mapping()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.as_str().unwrap(), v.as_str().unwrap()))
        // The fixture's own grammar clone, not the container's.
        .filter(|(k, _)| *k != "TREE_SITTER_AL_PATH")
        .collect();
    let jobs = set.iter().find(|(k, _)| *k == "CARGO_BUILD_JOBS");
    let jobs = jobs.expect("project.yaml sets CARGO_BUILD_JOBS").1;

    let r = repo();
    for bad in ["", "0", "04", "-1", "4 ", "4\n5", "default", "10000"] {
        let (code, text) = r.land(&["tools/tls-58-x"], &[("CARGO_BUILD_JOBS", bad)]);
        assert_eq!(code, Some(2), "{bad:?}: {text}");
        assert!(
            text.contains("a whole number from 1 to 9999"),
            "{bad:?}: {text}"
        );
    }
    assert!(r.calls().is_empty(), "{:?}", r.calls());

    let seen = "echo \"jobs ${CARGO_BUILD_JOBS-unset}\" >> \"$STUB_LOG\"";
    let mut env = set.clone();
    env.push(("STUB_CI_STEPS_HOOK", seen));
    env.push(("STUB_CDO_GATE_HOOK", seen));
    let (code, text) = r.land(&["tools/tls-58-x"], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!("land: local builds get CARGO_BUILD_JOBS={jobs} (")),
        "{text}"
    );
    let got = format!("jobs {jobs}");
    assert_eq!(
        r.calls(),
        [
            "ci-steps all",
            got.as_str(),
            "cdo-gate --skip-proven /cdo-ws",
            got.as_str()
        ]
    );

    let names = set.iter().map(|(k, _)| *k);
    let out = crate::clean_env::command("bash")
        .arg(root.join("scripts/cdo-gate"))
        .arg("--env-class")
        .args(names)
        .output()
        .unwrap();
    let classes = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(classes.lines().count(), set.len(), "{classes}");
    assert!(!classes.contains(" refused"), "{classes}");

    // cdo-speed's own answer. An empty CARGO_HOME: the machine's Cargo config is no matter here.
    let dir = tempfile::tempdir().unwrap();
    let code = "import importlib.machinery as m, importlib.util as u, os, sys\n\
                sys.dont_write_bytecode = True\n\
                sys.path.insert(0, sys.argv[1])\n\
                l = m.SourceFileLoader('s', os.path.join(sys.argv[1], 'cdo-speed'))\n\
                s = u.module_from_spec(u.spec_from_loader('s', l))\n\
                l.exec_module(s)\n\
                print(s.build_overrides(sys.argv[2]))\n";
    let out = crate::clean_env::command("python3")
        .arg("-c")
        .arg(code)
        .arg(root.join("scripts"))
        .arg(dir.path())
        .env("CARGO_HOME", dir.path())
        .envs(set.iter().copied())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[]\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// ⟨TLS-333⟩ Every name cdo-speed calls a build override (its `BUILD_ENV_EXACT`, and one
/// name per `BUILD_ENV_PREFIXES` entry; not its `BUILD_ENV_HARMLESS`), read from the script
/// itself: cdo-gate's `--env-class` says `refused` for each, and land, with all of them set,
/// refuses and names exactly these. A name added to cdo-speed's list and not to land's fails
/// here.
///
/// Proofs: /work/.al-sem/tools-notes/tls333/proofs.md.
#[test]
fn land_refuses_every_build_override() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let code = "import importlib.machinery as m, importlib.util as u, os, sys\n\
                sys.dont_write_bytecode = True\n\
                sys.path.insert(0, sys.argv[1])\n\
                l = m.SourceFileLoader('s', os.path.join(sys.argv[1], 'cdo-speed'))\n\
                s = u.module_from_spec(u.spec_from_loader('s', l))\n\
                l.exec_module(s)\n\
                names = list(s.BUILD_ENV_EXACT) + [p + 'X' for p in s.BUILD_ENV_PREFIXES]\n\
                print('\\n'.join(n for n in names if n not in s.BUILD_ENV_HARMLESS))\n";
    let out = crate::clean_env::command("python3")
        .arg("-c")
        .arg(code)
        .arg(root.join("scripts"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    assert!(names.len() > 30, "{names:?}");

    let out = crate::clean_env::command("bash")
        .arg(root.join("scripts/cdo-gate"))
        .arg("--env-class")
        .args(&names)
        .output()
        .unwrap();
    let classes = String::from_utf8_lossy(&out.stdout).into_owned();
    let refused: Vec<String> = names.iter().map(|n| format!("{n} refused")).collect();
    assert_eq!(classes.lines().collect::<Vec<_>>(), refused, "{classes}");

    let r = repo();
    let env: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x")).collect();
    let (code, text) = r.land(&["tools/tls-58-x"], &env);
    assert_eq!(code, Some(2), "{text}");
    let said = "build overrides are set, which no landing may pass to its builds: ";
    let line = text.lines().find_map(|l| l.split_once(said));
    let mut got: Vec<&str> = line.expect(&text).1.split_whitespace().collect();
    got.sort();
    assert_eq!(got, names, "{text}");
    assert!(r.calls().is_empty(), "{:?}", r.calls());
}

/// ⟨TLS-232⟩ land passes `--skip-proven` to cdo-gate (the exact call `cdo-gate
/// --skip-proven /cdo-ws`), `--full-cdo` leaves it out (the dry run says
/// which), and the phases cdo-gate skipped as proven (its `skipped` summary
/// lines, from a stub gate here) are copied to land's output, its verdict and
/// its PASS line; a run with none adds nothing.
///
/// Planned proofs (each one Edit in scripts/land, then `cargo test --test
/// tooling land_script::land_skips_proven`, reverted): `--full-cdo` ignored
/// (the flag always added) -> the `--full-cdo` call reads `--skip-proven`
/// (red); `cdo_proven` not called on the local path -> no `land: cdo-gate:`
/// skipped line and no verdict line (red).
#[test]
fn land_skips_proven_unless_full_cdo() {
    let r = repo();
    let (code, text) = r.land(&["--dry-run", "--full-cdo", "tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("; cdo-gate /"), "{text}");
    let skipped = "cdo-gate:   lib_cdo                    skipped   identical binaries and inputs: \
                   passed on tree 9f8e7d6c5b4a at 2026-12-03T08:40Z, 5 h ago";
    let hook = format!("echo '{skipped}'; echo 'cdo-gate: PASS (skipped as proven: lib_cdo)'");
    let (code, text) = r.land(&["tools/tls-58-x"], &[("STUB_CDO_GATE_HOOK", &hook)]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        r.calls(),
        ["ci-steps all", "cdo-gate --skip-proven /cdo-ws"]
    );
    assert!(text.contains(&format!("land: {skipped}\n")), "{text}");
    assert!(
        text.contains("land: PASS (cdo-gate skipped as proven: lib_cdo): landing/tls58 is gated"),
        "{text}"
    );
    let verdict = r.verdict();
    assert!(
        verdict.contains("\ncdo skipped-as-proven: lib_cdo\n"),
        "{verdict}"
    );
    r.reset_calls();
    let (code, text) = r.land(&["--full-cdo", "tools/tls-59-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(r.calls(), ["ci-steps all", "cdo-gate /cdo-ws"]);
    assert!(!text.contains("skipped as proven"), "{text}");
}

/// The real `scripts/merge-and-push`, with a bare origin and the landing
/// branch `scripts/land` built (stub gates). Told what the gates saw
/// (`MERGE_EXPECT_MASTER`, `MERGE_EXPECT_SOURCE`), it merges and pushes
/// nothing when the branch is another commit, when the merge would not give
/// the gated tree (a branch not built on master), or when master moved after
/// the gates (sol r1, r2). With all of them right it merges the branch's
/// commit, not a same-named tag (sol r2), and
/// pushes that merge.
///
/// Mutations: drop the source check, the tree check or the master check ->
/// that case merges or pushes; merge the bare name again -> the tag wins and
/// nothing is merged.
#[test]
fn merge_and_push_lands_only_what_the_gates_saw() {
    let r = repo();
    // ⟨TLS-299⟩ It runs only as the designated main checkout's own copy: master
    // gets the real one in place of the stub.
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/merge-and-push"),
        r.main.join("scripts/merge-and-push"),
    )
    .unwrap();
    git::run(&r.main, &["commit", "-qam", "the real merge-and-push"]);
    // origin (repo() makes it, empty) gets master.
    let origin = r.root.join("origin.git");
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    git::run(&r.main, &["fetch", "-q", "origin"]);
    let tmp = r.root.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let push = |branch: &str, master: &str, source: &str| {
        let mut cmd = std::process::Command::new("bash");
        cmd.arg(r.main.join("scripts/merge-and-push"))
            .arg(branch)
            .current_dir(&r.main);
        clean_env(&mut cmd);
        // ⟨TLS-323⟩ The stub cdo-gate answers `--may-publish` with yes (the real one:
        // `merge_and_push_needs_the_speed_proof_on_every_host`).
        let out = crate::on_host(crate::cdo_slot::owned(&mut cmd), "x86_64")
            .env("STUB_LOG", r.root.join("calls"))
            .env("TMPDIR", &tmp)
            .env("MERGE_EXPECT_MASTER", master)
            .env("MERGE_EXPECT_SOURCE", source)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let rev = |dir: &Path, what: &str| r.git(dir, &["rev-parse", what]);

    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let m1 = rev(&r.main, "master");
    let src = rev(&r.main, "landing/tls58");
    let refused = |what: &str, code: Option<i32>, text: &str| {
        assert_eq!(code, Some(1), "{what}: {text}");
        assert_eq!(rev(&r.main, "master"), m1, "{what}: master unchanged");
        assert_eq!(rev(&origin, "master"), m1, "{what}: nothing pushed");
    };
    let other = rev(&r.main, "tools/tls-59-x");
    let (code, text) = push("landing/tls58", &m1, &other);
    refused("another source", code, &text);
    assert!(
        text.contains("as the gates expected; nothing merged"),
        "{text}"
    );
    let unbuilt = rev(&r.main, "tools/tls-58-x");
    let (code, text) = push("tools/tls-58-x", &m1, &unbuilt);
    refused("not built on master", code, &text);
    assert!(text.contains("is not the gated tree"), "{text}");

    // A side commit lands on master after the gates saw m1.
    git::run(&r.main, &["commit", "-q", "--allow-empty", "-m", "side"]);
    let m2 = rev(&r.main, "master");
    let (code, text) = push("landing/tls58", &m1, &src);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("master is at"), "{text}");
    assert_eq!(rev(&r.main, "master"), m2);
    assert_eq!(rev(&origin, "master"), m1);
    // ⟨TLS-330⟩ land takes product code only on origin's own master.
    git::run(&r.main, &["push", "-q", "origin", "master"]);

    // Landed again on m2; then a tag named like the branch appears (made after
    // land chose the name: merge-and-push's `fetch origin master` brings no
    // tags, checked by hand 2026-11-14, so it would come from elsewhere). A
    // bare name would resolve to the tag, which git prefers over the branch.
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let src2 = rev(&r.main, "landing/tls58-2");
    git::run(&r.main, &["tag", "landing/tls58-2", &m1]);
    let (code, text) = push("landing/tls58-2", &m2, &src2);
    assert_eq!(code, Some(0), "{text}");
    // ⟨TLS-299⟩ On land's own `all ... land` record of the landing tree.
    assert!(
        text.contains("already passed 'ci-steps all' in scripts/land"),
        "{text}"
    );
    let pushed = rev(&origin, "master");
    assert_eq!(pushed, rev(&r.main, "master"));
    assert_eq!(rev(&r.main, "master^1"), m2);
    assert_eq!(rev(&r.main, "master^2"), src2, "the branch, not the tag");

    // Told what land's gates saw, a source already in master is no landing to
    // push (sol r4: that path skipped the tree check).
    let m3 = rev(&r.main, "master");
    let (code, text) = push("landing/tls58-2", &m3, &src2);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("which the gates did not expect"), "{text}");
    assert_eq!(rev(&r.main, "master"), m3);

    // The plain path (no expect variables), as run by hand: it merges the
    // branch's commit, not a same-named tag, and pushes that merge (Fable r3).
    r.branch("tools/tls-65-plain", &[("f65.txt", b"65".as_slice())]);
    let plain = rev(&r.main, "tools/tls-65-plain");
    git::run(&r.main, &["tag", "tools/tls-65-plain", &m1]);
    // ⟨TLS-299⟩ Its evidence, hand-written: a gh-ci record naming a commit of the
    // merged tree (the precondition stated, not produced).
    let merged = r.git(&r.main, &["merge-tree", "--write-tree", &m3, &plain]);
    let of_it = r.git(&r.main, &["commit-tree", &merged, "-m", "x"]);
    std::fs::write(
        r.main.join(".git/gate-passed").join(&merged),
        format!(
            "gh-ci 2026-12-10T00:00:00+00:00 run=1 attempt=1 sha={of_it} grammar={}\n",
            rev(&r.grammar(), "HEAD")
        ),
    )
    .unwrap();
    let (code, text) = push("tools/tls-65-plain", "", "");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(rev(&r.main, "master^1"), m3);
    assert_eq!(rev(&r.main, "master^2"), plain, "the branch, not the tag");
    assert_eq!(rev(&origin, "master"), rev(&r.main, "master"));
}

/// ⟨TLS-87⟩ land checks each branch's pre-submit CDO record (scripts/cdo-gate
/// writes it for a passing `--only` run, under the tree it ran on, in the
/// shared git directory). A branch changing product code (src/, Cargo.toml)
/// needs `harness,l4,output`; one changing only the subset's own goldens needs
/// their phases; docs, scripts, top-level Markdown and other tests need none.
/// No record is a loud warning naming the missing phases and the command to
/// run; under LAND_REQUIRE_PRESUBMIT=1 a refusal. A record for its head tree
/// satisfies it (hand-written here: the precondition stated, not produced). A
/// file moved out of src/ still counts (`--no-renames`). In a multi-branch
/// landing only the branch without its record is named.
///
/// Mutations (2026-11-18): the LAND_REQUIRE_PRESUBMIT refusal dropped -> the
/// branch with no record passes under it (red); `output_cdo` dropped from the
/// product need -> the src branch with only harness,l4 passes (red). Review r1
/// (Fable): `--no-renames` dropped -> the moved-out file counts at its new,
/// exempt path only and the branch passes (red); the exempt list widened to
/// all of tests/ -> the l4-golden branch passes with no record (red). Each
/// restored, green. Review r1 (sol): the merge by branch name, not the pinned
/// commit -> the landing's second parent is the moved tip (red); `cli_closure`
/// returning nothing -> the
/// output-helper branch passes (red); `core.quotePath=false` dropped -> the
/// docs branch with `docs/café.md` is refused (red).
#[test]
fn land_checks_the_pre_submit_cdo_record() {
    let r = repo();
    // (No docs/ folder here: `branch` makes the folders of the files it writes.)
    for d in ["src/engine", "tests/l4-summary-baseline", "tests/cli"] {
        std::fs::create_dir_all(r.main.join(d)).unwrap();
    }
    // A file on master that a branch moves out of src/.
    std::fs::write(r.main.join("src/engine/moved.rs"), "// moved\n".repeat(20)).unwrap();
    // The output phase's test and a helper it imports (review r1, sol).
    std::fs::write(
        r.main.join("tests/cli/output_cdo.rs"),
        "use crate::output_invariants::check;\n",
    )
    .unwrap();
    std::fs::write(r.main.join("tests/cli/output_invariants.rs"), "// v1\n").unwrap();
    git::run(
        &r.main,
        &[
            "add",
            "src/engine/moved.rs",
            "tests/cli/output_cdo.rs",
            "tests/cli/output_invariants.rs",
        ],
    );
    git::run(&r.main, &["commit", "-qm", "engine file"]);
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    r.branch(
        "tools/tls-66-outhelper",
        &[("tests/cli/output_invariants.rs", b"// v2\n")],
    );
    r.branch("tools/tls-61-src", &[("src/lib.rs", b"// x\n")]);
    r.branch("tools/tls-62-cargo", &[("Cargo.toml", b"[package]\n")]);
    // Review r2 (sol): test data the harness reads.
    r.branch(
        "tools/tls-68-fixture",
        &[("tests/fixtures/events/x.al", b"// x\n")],
    );
    r.branch(
        "tools/tls-63-docs",
        &[
            ("docs/n.md", b"x\n"),
            // Review r1 (sol): git quotes a non-ASCII path by default, which
            // would hide the docs/ prefix.
            ("docs/café.md", b"x\n"),
            // Review r2 (sol): a tab is quoted even with core.quotePath=false.
            ("docs/tab\there.md", b"x\n"),
            ("scripts/extra", b"x\n"),
            ("README.md", b"x\n"),
            ("tests/cli/other.rs", b"// x\n"),
        ],
    );
    r.branch(
        "tools/tls-64-l4gold",
        &[("tests/l4-summary-baseline/x.json", b"{}\n")],
    );
    git::run(&r.main, &["switch", "-qc", "tools/tls-65-move", "master"]);
    // (A switch back to master removed the emptied folder.)
    std::fs::create_dir_all(r.main.join("tests/cli")).unwrap();
    git::run(
        &r.main,
        &["mv", "src/engine/moved.rs", "tests/cli/moved.rs"],
    );
    git::run(&r.main, &["commit", "-qm", "move"]);
    git::run(&r.main, &["switch", "-q", "master"]);
    let require = [("LAND_REQUIRE_PRESUBMIT", "1")];
    let record = |branch: &str, phases: &str| {
        let tree = r.git(&r.main, &["rev-parse", &format!("{branch}^{{tree}}")]);
        let dir = r.main.join(".git/cdo-presubmit");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(tree), phases).unwrap();
    };

    let all = "l4_summary_differential\noutput_cdo\nprogram_resolve_harness\n";

    // No record: a loud warning, the run goes on.
    let (code, text) = r.land(&["--dry-run", "tools/tls-61-src"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("WARNING: 'tools/tls-61-src' has no passing pre-submit CDO record")
            && text.contains("missing program_resolve_harness l4_summary_differential output_cdo")
            && text.contains("scripts/cdo-gate --only harness,l4,output <CDO_WS>"),
        "{text}"
    );
    // ... and a refusal when required.
    let (code, text) = r.land(&["--dry-run", "tools/tls-61-src"], &require);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("no pre-submit CDO record for tools/tls-61-src"),
        "{text}"
    );

    // harness,l4 alone is not enough for product code.
    record(
        "tools/tls-61-src",
        "l4_summary_differential\nprogram_resolve_harness\n",
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-61-src"], &require);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("missing output_cdo"), "{text}");
    // With the full record for its head tree: accepted.
    record("tools/tls-61-src", all);
    let (code, text) = r.land(&["--dry-run", "tools/tls-61-src"], &require);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("'tools/tls-61-src' pre-submit CDO record: program_resolve_harness l4_summary_differential output_cdo"),
        "{text}"
    );

    // Cargo.toml is product code too.
    let (code, text) = r.land(&["--dry-run", "tools/tls-62-cargo"], &require);
    assert_eq!(code, Some(1), "{text}");

    // An l4 golden re-mint needs harness,l4 (no output).
    let (code, text) = r.land(&["--dry-run", "tools/tls-64-l4gold"], &require);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("missing program_resolve_harness l4_summary_differential")
            && !text.contains("output_cdo"),
        "{text}"
    );
    record(
        "tools/tls-64-l4gold",
        "l4_summary_differential\nprogram_resolve_harness\n",
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-64-l4gold"], &require);
    assert_eq!(code, Some(0), "{text}");

    // A file moved out of src/ into an exempt place still counts.
    let (code, text) = r.land(&["--dry-run", "tools/tls-65-move"], &require);
    assert_eq!(code, Some(1), "a move out of src/ was exempt: {text}");

    // Docs, scripts, top-level Markdown, other tests: no record needed.
    let (code, text) = r.land(&["--dry-run", "tools/tls-63-docs"], &require);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("pre-submit"), "{text}");

    // ⟨TLS-162⟩ The test runner's configuration needs none either (break: the filter back to
    // `^tests/`). Beside a source file it does, and so does another file of .config/ (breaks:
    // the filter on all of .config/, and without its `$`).
    r.branch(
        "tools/tls-69-nextest",
        &[
            (".config/nextest.toml", b"# x\n"),
            ("tests/cli/other.rs", b"// x\n"),
        ],
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-69-nextest"], &require);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("pre-submit"), "{text}");
    r.branch(
        "tools/tls-70-both",
        &[
            (".config/nextest.toml", b"# x\n"),
            ("src/lib.rs", b"// x\n"),
        ],
    );
    r.branch("tools/tls-71-config", &[(".config/other.toml", b"# x\n")]);
    r.branch("tools/tls-72-near", &[(".config/nextest.toml.x", b"# x\n")]);
    for b in [
        "tools/tls-70-both",
        "tools/tls-71-config",
        "tools/tls-72-near",
    ] {
        let (code, text) = r.land(&["--dry-run", b], &require);
        assert_eq!(code, Some(1), "{b}: {text}");
        assert!(
            text.contains("missing program_resolve_harness l4_summary_differential output_cdo"),
            "{b}: {text}"
        );
    }

    // Review r1 (sol): the branch gains a commit after the checks (here: moved
    // to one adding a source file): the landing merges the commit that was
    // checked, not the new tip. Break: the merge by branch name.
    let rev = |what: &str| r.git(&r.main, &["rev-parse", what]);
    r.branch("tools/tls-67-late", &[("docs/late-ok.md", b"x\n")]);
    let checked = rev("tools/tls-67-late");
    git::run(&r.main, &["switch", "-q", "tools/tls-67-late"]);
    std::fs::write(r.main.join("src/late.rs"), "// late\n").unwrap();
    git::run(&r.main, &["add", "src/late.rs"]);
    git::run(&r.main, &["commit", "-qm", "late source"]);
    let late = rev("tools/tls-67-late");
    git::run(&r.main, &["switch", "-q", "master"]);
    git::run(&r.main, &["branch", "-qf", "tools/tls-67-late", &checked]);
    let main = r.main.to_str().unwrap().to_string();
    let hook = format!("git -C '{main}' branch -qf tools/tls-67-late {late}");
    let (code, text) = r.land(
        &["tools/tls-67-late"],
        &[("LAND_TEST_AFTER_CHECK", hook.as_str())],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(rev("tools/tls-67-late"), late, "precondition: it moved");
    assert_eq!(
        rev("landing/tls67^2"),
        checked,
        "the landing merged a commit no check saw"
    );

    // Review r2 (sol): a fixture change needs the record too. Break: tests/
    // fixtures/ left exempt with the other tests.
    let (code, text) = r.land(&["--dry-run", "tools/tls-68-fixture"], &require);
    assert_eq!(code, Some(1), "a fixture change was exempt: {text}");
    assert!(
        text.contains("missing program_resolve_harness l4_summary_differential output_cdo"),
        "{text}"
    );

    // Review r1 (sol): a helper the output test imports is output's input too.
    let (code, text) = r.land(&["--dry-run", "tools/tls-66-outhelper"], &require);
    assert_eq!(code, Some(1), "an output helper was exempt: {text}");
    assert!(
        text.contains("missing program_resolve_harness l4_summary_differential output_cdo"),
        "{text}"
    );

    // Several branches: only the one without its record is named.
    let (code, text) = r.land(
        &["--dry-run", "tools/tls-61-src", "tools/tls-62-cargo"],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("WARNING: 'tools/tls-62-cargo'")
            && !text.contains("WARNING: 'tools/tls-61-src'"),
        "{text}"
    );
}

/// ⟨TLS-178⟩ The command `land` runs carries no keeper hook
/// (`CDO_SLOT_TEST_KEEPER_OWNER`, which `clean_env` sets for every other
/// script): land refuses every declared test hook, so a land test given it
/// would only test the refusal. The refusal itself stays pinned by
/// `land_no_speed_takes_a_reason_and_passes_the_flag`'s hook list.
///
/// Mutation (2026-12-03): `land_cmd`'s `env_remove` dropped -> the hook is set
/// here (red), and `r.land` tests exit 2 ("test hooks are set ...:
/// CDO_SLOT_TEST_KEEPER_OWNER"); restored, green.
#[test]
fn land_cmd_carries_no_keeper_hook() {
    let r = repo();
    let cmd = r.land_cmd(&r.scripts().join("land"), &[], &[]);
    let set: Vec<_> = cmd
        .get_envs()
        .filter(|(k, v)| k.to_str() == Some("CDO_SLOT_TEST_KEEPER_OWNER") && v.is_some())
        .collect();
    assert!(
        set.is_empty(),
        "land's command carries the keeper hook: {set:?}"
    );
}

/// ⟨TLS-228⟩ The stub gates log the grammar they would build: the path in
/// `TREE_SITTER_AL_PATH` and that checkout's HEAD.
const LOG_GRAMMAR: &str = "echo \"grammar $TREE_SITTER_AL_PATH $(git -C \"$TREE_SITTER_AL_PATH\" rev-parse HEAD)\" >> \"$STUB_LOG\"";

/// The modification time of land's checkout of `src/parser.c`, in ns.
fn parser_mtime(r: &Repo) -> u128 {
    std::fs::metadata(r.land_grammar().join("src/parser.c"))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// ⟨TLS-228, sol r2 #1⟩ The gates build land's OWN grammar checkout at the
/// commit master names, so the shared clone moving
/// during the gates (here: to `v1` while ci runs) never reaches them. A second
/// landing on the same commit re-points the checkout without touching a file
/// (a fixed path and no rewrite: al-syntax's build reruns on either).
///
/// Proof (2026-12-03): `export TREE_SITTER_AL_PATH="$land_grammar"` changed to
/// the shared clone -> red (cdo logged `/grammar` at v1); the re-point branch
/// made unreachable (always a remake) -> red (the second land made the
/// checkout again); each restored -> passed.
#[test]
fn land_gates_build_its_own_grammar_checkout() {
    let r = repo();
    let v2 = r.git(&r.grammar(), &["rev-parse", "v2"]);
    let move_shared = format!(
        "{LOG_GRAMMAR}; git -C '{}' checkout -q v1",
        r.grammar().display()
    );
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[
            ("STUB_CI_STEPS_HOOK", &move_shared),
            ("STUB_CDO_GATE_HOOK", LOG_GRAMMAR),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("made land's grammar checkout"), "{text}");
    let seen = format!("grammar /land-grammar {v2}");
    assert_eq!(
        r.calls(),
        [
            "ci-steps all",
            seen.as_str(),
            "cdo-gate --skip-proven /cdo-ws",
            seen.as_str()
        ]
    );

    // ⟨TLS-512⟩ The shared clone still on v1, with an edited and an untracked file: land takes
    // the commit master names, so the next landing re-points, touching nothing.
    std::fs::write(r.grammar().join("src/parser.c"), "edited").unwrap();
    std::fs::write(r.grammar().join("stray"), "x").unwrap();
    let before = parser_mtime(&r);
    r.reset_calls();
    let (code, text) = r.land(&["tools/tls-59-x"], &[("STUB_CDO_GATE_HOOK", LOG_GRAMMAR)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("made land's grammar checkout"), "{text}");
    assert_eq!(
        r.calls(),
        [
            "ci-steps all",
            "cdo-gate --skip-proven /cdo-ws",
            seen.as_str()
        ]
    );
    assert_eq!(
        parser_mtime(&r),
        before,
        "a re-point to the same commit rewrote a file"
    );
}

/// ⟨TLS-516⟩ Without `TREE_SITTER_AL_PATH` the shared clone is the main checkout's
/// `tree-sitter-al` (here a link, as in the container), never one in the gate worktree; without
/// that either, land refuses before it merges anything.
#[test]
fn land_without_the_variable_takes_the_main_checkouts_grammar() {
    let r = repo();
    let v2 = r.git(&r.grammar(), &["rev-parse", "v2"]);
    let env = [
        ("TREE_SITTER_AL_PATH", ""),
        ("STUB_CDO_GATE_HOOK", LOG_GRAMMAR),
    ];
    let link = r.main.join("tree-sitter-al");
    std::fs::remove_file(&link).unwrap();
    let (code, text) = r.land(&["tools/tls-58-x"], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("land: no grammar clone at "), "{text}");
    assert!(r.calls().is_empty(), "{:?}", r.calls());
    // A missing worktree is still named (git's failure on it ended land without a word).
    let gone = format!("--worktree={}", r.root.join("gone").display());
    let (code, text) = r.land(&[&gone, "tools/tls-58-x"], &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("land: no gate worktree at "), "{text}");

    std::os::unix::fs::symlink(r.grammar(), &link).unwrap();
    let (code, text) = r.land(&["tools/tls-58-x"], &env);
    assert_eq!(code, Some(0), "{text}");
    let seen = format!("grammar /land-grammar {v2}");
    assert_eq!(
        r.calls(),
        [
            "ci-steps all",
            "cdo-gate --skip-proven /cdo-ws",
            seen.as_str()
        ]
    );
}

/// ⟨TLS-228, Fable r3⟩ A replaced shared clone (TREE_SITTER_AL_PATH names a
/// new clone; the old one is still a repository) leaves land's checkout a
/// worktree of the OLD one: land remakes it from the new clone. A folder there that was never a git
/// worktree is not land's to delete: refused, left as it is.
///
/// Proof (2026-12-03): the common-dir comparison dropped -> red (no remake).
/// The first version moved the old clone aside, which broke the worktree link
/// so the toplevel check remade it anyway: that break came back GREEN, and the
/// test now keeps the old clone in place. Restored -> passed.
#[test]
fn land_remakes_its_grammar_checkout_for_a_replaced_clone() {
    let r = repo();
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    // The old clone stays where it was (its worktree link still works), so
    // only the common-dir comparison sees that the checkout is not the new
    // clone's.
    let new = r.root.join("grammar-new");
    git::run(
        &r.root,
        &[
            "clone",
            "-q",
            r.grammar().to_str().unwrap(),
            new.to_str().unwrap(),
        ],
    );
    let (code, text) = r.land(
        &["tools/tls-59-x"],
        &[("TREE_SITTER_AL_PATH", new.to_str().unwrap())],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("made land's grammar checkout"), "{text}");
    let common = |d: &Path| {
        r.git(
            d,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
    };
    assert_eq!(common(&r.land_grammar()), common(&new));

    // Not a git worktree: refused before any merge, the folder untouched.
    std::fs::remove_dir_all(r.land_grammar()).unwrap();
    std::fs::create_dir_all(r.land_grammar()).unwrap();
    std::fs::write(r.land_grammar().join("keep"), "mine").unwrap();
    r.branch("tools/tls-61-x", &[("f61.txt", b"61")]);
    let (code, text) = r.land(&["tools/tls-61-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("exists and is no git worktree"), "{text}");
    assert!(r.land_grammar().join("keep").exists());
    assert_eq!(
        r.landing_branches(),
        ["landing/tls58", "landing/tls59"],
        "{text}"
    );
}

/// ⟨TLS-512⟩ A branch may move the grammar, alone and to a commit on the grammar's public main
/// (here `upstream`, the shared clone's origin); an answer that does not come is a refusal. The
/// gates then build that commit, wherever the shared clone stands. ⟨TLS-228, Fable r3 P2⟩ A dry
/// run takes no lock, so it says so and never re-points land's checkout.
#[test]
fn a_branch_moves_the_grammar_alone_and_only_along_its_public_main() {
    let r = repo();
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    r.reset_calls();
    let g = r.grammar();
    let v2 = r.git(&g, &["rev-parse", "v2"]);
    let before = parser_mtime(&r);
    // v3 is only a commit in the clone at first; main there stays on v2.
    git::run(&g, &["switch", "-q", "--detach", "v2"]);
    let v3 = crate::grammar_commit(&g, "v3", "v3");
    git::run(&g, &["checkout", "-q", "v2"]);
    r.grammar_branch("tools/tls-61-v3", &v3, "v3");
    let refused = |args: &[&str], why: &str| {
        let (code, text) = r.land(args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains(why) && text.contains("nothing was merged"),
            "{args:?}: {text}"
        );
        assert!(r.calls().is_empty(), "a gate ran: {text}");
    };
    let branch = "tools/tls-61-v3";
    refused(&["tools/tls-59-x", branch], "such a branch lands alone");
    refused(&[branch], "can't be told: git fetch");
    let upstream = r.root.join("upstream");
    git::run(
        &r.root,
        &[
            "clone",
            "-q",
            "--bare",
            g.to_str().unwrap(),
            upstream.to_str().unwrap(),
        ],
    );
    git::run(&g, &["remote", "add", "origin", upstream.to_str().unwrap()]);
    refused(&[branch], "is not on the grammar's public main");
    git::run(
        &g,
        &["push", "-q", "origin", &format!("{v3}:refs/heads/main")],
    );
    // Once it was there, a lost upstream is still no yes.
    let (code, text) = r.land(&["--dry-run", branch], &[]);
    assert_eq!(code, Some(0), "{text}");
    let says = format!("moves the grammar from {} to {}", &v2[..8], &v3[..8]);
    assert!(text.contains(&says), "{text}");
    assert_eq!(r.git(&r.land_grammar(), &["rev-parse", "HEAD"]), v2);
    assert_eq!(parser_mtime(&r), before);
    let away = r.root.join("upstream-away");
    std::fs::rename(&upstream, &away).unwrap();
    refused(&[branch], "can't be told: git fetch");
    std::fs::rename(&away, &upstream).unwrap();

    // Product code and `--push`: the proof names both grammars, master's and the branch's.
    let env = [
        ("STUB_CDO_GATE_HOOK", LOG_GRAMMAR),
        ("STUB_BASE_GRAMMAR", &v2),
    ];
    let (code, text) = r.land(&["--push", branch], &env);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        r.calls().contains(&format!("grammar /land-grammar {v3}")),
        "{text}"
    );
    assert_eq!(r.git(&g, &["rev-parse", "HEAD"]), v2, "the clone moved");
}

/// ⟨TLS-357⟩ Every branch must name the grammar land's checkout goes to, and origin's master
/// one the shared clone has and verifies: else refused before any merge, with the CDO slot
/// never taken, dry run or not.
#[test]
fn land_refuses_a_branch_or_base_naming_another_grammar() {
    let r = repo();
    let v1 = r.git(&r.grammar(), &["rev-parse", "v1"]);
    let v2 = r.git(&r.grammar(), &["rev-parse", "v2"]);
    let untouched = |text: &str| {
        assert!(r.landing_branches().is_empty(), "{text}");
        assert!(r.calls().is_empty(), "a gate ran: {text}");
        assert!(!r.root.join("slot").exists(), "it took the slot: {text}");
    };
    // A branch that forked while master named v1, alone or after a good one; the shared clone
    // on v1 changes nothing.
    crate::stamp_grammar(&r.main, &v1[..8], "v1");
    git::run(&r.main, &["commit", "-qam", "grammar v1"]);
    r.branch("tools/tls-61-old", &[("docs.md", b"docs")]);
    crate::stamp_grammar(&r.main, &v2[..8], "v2");
    git::run(&r.main, &["commit", "-qam", "grammar v2"]);
    git::run(&r.grammar(), &["checkout", "-q", "--detach", "v1"]);
    for args in [
        &["tools/tls-61-old"][..],
        &["--dry-run", "tools/tls-61-old"],
        &["tools/tls-58-x", "tools/tls-61-old"],
    ] {
        let (code, text) = r.land(args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains(&format!(
                "names grammar {}, as master did where it forked, but master names {} now",
                &v1[..8],
                &v2[..8]
            )) && text.contains("tools/tls-61-old (")
                && text.contains("rebase onto master first"),
            "{text}"
        );
        untouched(&text);
    }
    // A branch whose stamp names a commit the shared clone does not have.
    r.grammar_branch("tools/tls-62-gone", "abcdef12", "v2");
    let (code, text) = r.land(&["tools/tls-62-gone"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("names grammar abcdef12, which") && text.contains("does not have"),
        "{text}"
    );
    untouched(&text);

    // origin's master naming a grammar the shared clone does not have (tls-58 still names
    // v2: it branched before).
    crate::stamp_grammar(&r.main, "abcdef12", "v2");
    git::run(&r.main, &["commit", "-qam", "stamp gone"]);
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    let (code, text) = r.land(&["--dry-run", "tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("the base origin/master (")
            && text.contains("its speed build would stop")
            && text
                .contains("the way out: fix master's tree-sitter-al.commit or sidecar, or fetch")
            && text.contains("a pull request the owner merges"),
        "{text}"
    );
    untouched(&text);
}

/// ⟨TLS-358⟩ The landing tree must name that grammar too, not only each tip. ⟨TLS-512⟩ A branch
/// from before tree-sitter-al.commit moves the grammar in its stamp alone, while master has got
/// the file since: the tip names v3 (on the public main), the merge v2 in its file and v3 in its
/// stamp. Refused on the predicted merge, dry run or not, before the CDO slot is taken.
#[test]
fn land_refuses_a_landing_tree_naming_another_grammar() {
    let r = repo();
    let g = r.grammar();
    let v2 = r.git(&g, &["rev-parse", "v2"]);
    let v3 = crate::grammar_commit(&g, "v3", "v2");
    git::run(&g, &["remote", "add", "origin", g.to_str().unwrap()]);
    r.grammar_branch("tools/tls-61-stamp", &v3, "v2");
    std::fs::write(r.main.join("tree-sitter-al.commit"), format!("{v2}\n")).unwrap();
    git::run(&r.main, &["add", "tree-sitter-al.commit"]);
    git::run(&r.main, &["commit", "-qm", "the file"]);
    for args in [
        &["--dry-run", "tools/tls-61-stamp"][..],
        &["tools/tls-61-stamp"],
    ] {
        let (code, text) = r.land(args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains("the landing tree (")
                && text.contains(&format!("tree-sitter-al.commit names {v2}, but the stamp"))
                && text.contains(&v3[..8]),
            "{args:?}: {text}"
        );
        assert!(r.landing_branches().is_empty(), "{text}");
        assert!(!r.root.join("slot").exists(), "it took the slot: {text}");
    }

    // A branch that deletes the file, its stamp still master's: refused, on GitHub's path too.
    git::run(&r.main, &["switch", "-qc", "tools/tls-62-gone", "master"]);
    git::run(&r.main, &["rm", "-q", "tree-sitter-al.commit"]);
    git::run(&r.main, &["commit", "-qm", "gone"]);
    git::run(&r.main, &["switch", "-q", "master"]);
    let dry = &["--dry-run", "tools/tls-62-gone"];
    for (code, text) in [
        r.land(dry, &[]),
        r.land(&dry[1..], &[]),
        r.gh_land(dry, "[]", &[], &[]),
        r.gh_land(&dry[1..], "[]", &[], &[]),
    ] {
        assert_eq!(code, Some(1), "{text}");
        assert!(
            text.contains("has no tree-sitter-al.commit, which master has: a branch deletes it"),
            "{text}"
        );
        assert!(r.landing_branches().is_empty(), "{text}");
        assert!(!r.root.join("slot").exists(), "it took the slot: {text}");
    }
}

/// ⟨TLS-228, Fable P2-3⟩ One land at a time, by the land lock (the CDO slot is
/// not held for a whole landing on every path): a land that finds it held waits,
/// and gives up after LAND_SLOT_TIMEOUT_S having changed nothing; once it is
/// free, the land runs. A dry run takes no lock.
///
/// Proof (2026-12-03): the `flock -n 9` check replaced by `false` (no lock
/// taken) -> red (the first land ran); restored -> passed.
#[test]
fn land_waits_for_the_land_lock() {
    let r = repo();
    let lock = r.main.join(".git/land.lock");
    let mut cmd = std::process::Command::new("flock");
    // -o: sleep does not inherit the lock, so killing flock frees it. ⟨TLS-400⟩ `Reap`
    // kills the whole group on drop: a local drop that killed only flock left `sleep
    // 600` holding the test's output (nextest's LEAK).
    cmd.arg("-o").arg(&lock).args(["sleep", "600"]);
    let holder = crate::cdo_slot::Reap(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    // Until the holder has the lock: a `flock -n` of our own fails.
    let held = || {
        !std::process::Command::new("flock")
            .args(["-n"])
            .arg(&lock)
            .arg("true")
            .status()
            .unwrap()
            .success()
    };
    let t0 = std::time::Instant::now();
    while !held() {
        assert!(
            t0.elapsed().as_secs() < 30,
            "the holder never took the lock"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let (code, text) = r.land(&["--dry-run", "tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "a dry run takes no lock: {text}");
    let (code, text) = r.land(&["tools/tls-58-x"], &[("LAND_SLOT_TIMEOUT_S", "1")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("another land holds"), "{text}");
    assert!(text.contains("the land lock"), "{text}");
    assert!(
        r.calls().is_empty() && r.landing_branches().is_empty(),
        "{text}"
    );
    // The GitHub path waits on the same lock (Fable P2-3: both orders).
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_GREEN],
        &[("LAND_SLOT_TIMEOUT_S", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("the land lock"), "{text}");
    assert!(r.gh_calls().iter().all(|c| !c.contains("workflow run")));
    drop(holder);
    let (code, text) = r.land(&["tools/tls-58-x"], &[("LAND_SLOT_TIMEOUT_S", "5")]);
    assert_eq!(code, Some(0), "{text}");
}

// ---- TLS-228: the GitHub path --------------------------------------------

/// One dispatched run, id 7, this landing's, for the landing commit.
const GH_LIST: &str = r#"[{"databaseId":7,"headSha":"@SHA@","displayTitle":"@TITLE@"}]"#;
const GH_PENDING: &str = r#"{"headSha":"@SHA@","displayTitle":"@TITLE@","status":"in_progress","conclusion":"","url":"https://gh/7","attempt":1,"jobs":[]}"#;
const GH_GREEN: &str = r#"{"headSha":"@SHA@","displayTitle":"@TITLE@","status":"completed","conclusion":"success","url":"https://gh/7","attempt":1,"jobs":[{"name":"test","conclusion":"success"},{"name":"release","conclusion":"success"}]}"#;
const GH_RED: &str = r#"{"headSha":"@SHA@","displayTitle":"@TITLE@","status":"completed","conclusion":"failure","url":"https://gh/7","attempt":2,"jobs":[{"name":"test","conclusion":"failure"},{"name":"release","conclusion":"success"}]}"#;
const GH_CANCELLED: &str = r#"{"headSha":"@SHA@","displayTitle":"@TITLE@","status":"completed","conclusion":"cancelled","url":"https://gh/7","attempt":1,"jobs":[{"name":"test","conclusion":"cancelled"},{"name":"release","conclusion":"cancelled"}]}"#;
const GH_NO_RELEASE: &str = r#"{"headSha":"@SHA@","displayTitle":"@TITLE@","status":"completed","conclusion":"success","url":"https://gh/7","attempt":1,"jobs":[{"name":"test","conclusion":"success"}]}"#;

/// The flow-timings lines of phase `phase`, event `end`.
/// ⟨TLS-299 TB4⟩ land's `all ... land` record is trusted by merge-and-push, so land
/// runs only in the operator's designated paths, and only with no process in them:
/// no designation file, a gate worktree or LAND_GRAMMAR the file does not name, a
/// process with its cwd in the gate worktree, or a pid the drain cannot read: each
/// refuses before anything is touched (the gate worktree's HEAD, no land grammar
/// checkout, no gate, no landing branch). The control lands and writes the record,
/// which merge-and-push's own reader trusts as `all`.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn land_runs_only_in_the_designated_paths_with_no_process_in_them() {
    let r = repo();
    let gate_head = r.git(&r.gate, &["rev-parse", "HEAD"]);
    let refused = |what: &str, env: &[(&str, &str)], why: &str| {
        let (code, text) = r.land(&["tools/tls-58-x"], env);
        assert_eq!(code, Some(1), "{what}: {text}");
        assert!(text.contains(why), "{what}: want {why:?}: {text}");
        assert_eq!(
            r.git(&r.gate, &["rev-parse", "HEAD"]),
            gate_head,
            "{what}: {text}"
        );
        assert!(!r.land_grammar().exists(), "{what}: {text}");
        assert!(r.calls().is_empty(), "{what}: a gate ran: {text}");
        assert!(r.landing_branches().is_empty(), "{what}: {text}");
    };
    let designation = r.main.join(".git/alsem-designated");
    let saved = std::fs::read_to_string(&designation).unwrap();
    std::fs::remove_file(&designation).unwrap();
    refused("no designation", &[], "no designation file");
    let elsewhere = r.root.join("elsewhere");
    std::fs::write(
        &designation,
        saved.replace(
            &format!("land-worktree={}", r.gate.canonicalize().unwrap().display()),
            &format!("land-worktree={}", elsewhere.display()),
        ),
    )
    .unwrap();
    refused("another worktree", &[], "is not the designated one");
    std::fs::write(&designation, &saved).unwrap();
    let other = elsewhere.join("grammar");
    refused(
        "another LAND_GRAMMAR",
        &[("LAND_GRAMMAR", other.to_str().unwrap())],
        "is not the designated one",
    );

    // A process sitting in the gate worktree (an orphan of a killed landing).
    struct Owned(std::process::Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let sitter = Owned(
        std::process::Command::new("sleep")
            .arg("600")
            .current_dir(&r.gate)
            .spawn()
            .unwrap(),
    );
    let busy = r.root.join("busy-pids");
    std::fs::write(&busy, sitter.0.id().to_string()).unwrap();
    refused(
        "a process in the gate worktree",
        &[],
        &format!("busy: pid {} holds a path inside", sitter.0.id()),
    );
    drop(sitter);
    // A pid the drain cannot read: in a stand-in /proc, pid 88 whose task list
    // cannot be listed while the pid is there.
    // ⟨TLS-299 r2⟩ `88/task` is a regular file, not a folder: listing it fails for
    // root too (a chmod 000 folder does not stop root).
    let proc = r.root.join("busy-pids-proc");
    std::fs::create_dir_all(proc.join("88")).unwrap();
    std::fs::write(proc.join("88/task"), "not a folder").unwrap();
    std::fs::write(&busy, "88").unwrap();
    refused("an unreadable pid", &[], "cannot read /proc of pids 88");
    std::fs::remove_dir_all(&proc).unwrap();
    std::fs::remove_file(&busy).unwrap();

    // The control: it lands, and the record names the landing commit, its tree and
    // the grammar; merge-and-push's reader trusts it.
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let (landed, tree) = (
        r.git(&r.gate, &["rev-parse", "HEAD"]),
        r.git(&r.gate, &["rev-parse", "HEAD^{tree}"]),
    );
    let v2 = r.git(&r.grammar(), &["rev-parse", "v2"]);
    let record = std::fs::read_to_string(r.main.join(".git/gate-passed").join(&tree)).unwrap();
    assert!(
        record.starts_with("all ")
            && record.ends_with(&format!(" land sha={landed} tree={tree} grammar={v2}\n")),
        "{record:?}"
    );
    assert_eq!(reader_step(&r, &record, &tree, &v2), "all", "{record:?}");
    assert_eq!(gate_passed_temps(&r), Vec::<String>::new());

    // ⟨TLS-299 r1⟩ A process in land's grammar checkout (there now) refuses too.
    let sitter = Owned(
        std::process::Command::new("sleep")
            .arg("600")
            .current_dir(r.land_grammar())
            .spawn()
            .unwrap(),
    );
    std::fs::write(&busy, sitter.0.id().to_string()).unwrap();
    r.reset_calls();
    let (code, text) = r.land(&["tools/tls-59-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(&format!("busy: pid {} holds a path inside", sitter.0.id())),
        "{text}"
    );
    assert!(r.calls().is_empty(), "a gate ran: {text}");
}

/// ⟨TLS-299 r1⟩ The drain runs again after the slot wait, just before the first
/// refresh: a process that enters the gate worktree while land waits for the CDO slot
/// refuses the landing before anything is touched.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn land_drains_again_after_the_slot_wait() {
    let r = repo();
    let gate_head = r.git(&r.gate, &["rev-parse", "HEAD"]);
    struct Owned(std::process::Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let sitter = Owned(
        std::process::Command::new("sleep")
            .arg("600")
            .current_dir(&r.gate)
            .spawn()
            .unwrap(),
    );
    // The process "enters" while land acquires the slot: only then does the drain's
    // pid list name it.
    let land = wrapped_land(
        &r,
        &format!(
            "[ \"$1\" != acquire ] || echo {} > '{}'",
            sitter.0.id(),
            r.root.join("busy-pids").display()
        ),
    );
    let (code, text) = run_out(r.land_cmd(&land, &["tools/tls-58-x"], &[]));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(&format!("busy: pid {} holds a path inside", sitter.0.id())),
        "{text}"
    );
    assert_eq!(r.git(&r.gate, &["rev-parse", "HEAD"]), gate_head);
    assert!(!r.land_grammar().exists(), "{text}");
    assert!(r.calls().is_empty(), "a gate ran: {text}");
}

/// ⟨TLS-299 r1⟩ What land checks before it trusts its own gate:
/// - an assume-unchanged or skip-worktree entry in the gate worktree or land's grammar
///   checkout refuses at the start, and one set during `ci-steps all` fails the
///   recheck: no `all ... land` record either way;
/// - a passing `ci-steps all` that wrote no pass of its own (gate-local/<tree>) lands
///   but publishes no record;
/// - a lane's copy of land, a relative core.hooksPath and a prune-worktrees without
///   `--busy` refuse before any gate.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn land_publishes_only_what_ci_steps_itself_would_record() {
    let r = repo();
    let gp = r.main.join(".git/gate-passed");
    let records = || -> Vec<String> {
        std::fs::read_dir(&gp)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default()
    };
    let no_gate = |what: &str, args: &[&str], env: &[(&str, &str)], why: &str| {
        r.reset_calls();
        let (code, text) = r.land(args, env);
        assert_eq!(code, Some(1), "{what}: {text}");
        assert!(text.contains(why), "{what}: want {why:?}: {text}");
        assert!(r.calls().is_empty(), "{what}: a gate ran: {text}");
        assert!(records().is_empty(), "{what}: a record: {text}");
    };
    // A hidden entry in the gate worktree.
    git::run(&r.gate, &["update-index", "--assume-unchanged", "a.txt"]);
    no_gate(
        "assume-unchanged",
        &["tools/tls-58-x"],
        &[],
        "has an assume-unchanged or skip-worktree entry (h a.txt)",
    );
    git::run(&r.gate, &["update-index", "--no-assume-unchanged", "a.txt"]);
    // One set during ci-steps all: the recheck fails, nothing recorded.
    r.reset_calls();
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[(
            "STUB_CI_STEPS_HOOK",
            "git update-index --skip-worktree a.txt",
        )],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("the gate worktree has an assume-unchanged or skip-worktree entry (S a.txt)"),
        "{text}"
    );
    assert!(records().is_empty(), "{text}");
    git::run(&r.gate, &["update-index", "--no-skip-worktree", "a.txt"]);
    // A hidden entry in land's grammar checkout (made by the run above).
    git::run(
        &r.land_grammar(),
        &["update-index", "--skip-worktree", "src/parser.c"],
    );
    no_gate(
        "skip-worktree in land's grammar",
        &["tools/tls-58-x"],
        &[],
        "has an assume-unchanged or skip-worktree entry (S src/parser.c)",
    );
    git::run(
        &r.land_grammar(),
        &["update-index", "--no-skip-worktree", "src/parser.c"],
    );

    // A lane's copy of land.
    let copy = r.root.join("lane-land");
    std::fs::create_dir_all(&copy).unwrap();
    for f in [
        "land",
        "cdo-slot",
        "changelog-merge",
        "awake-clock",
        "mem-floor",
        "gate-env",
        // TLS-412: land sources it, and runs privacy-scan before a push.
        "gh-run",
        "privacy-scan",
    ] {
        let from = r.scripts().join(f);
        if f == "land" {
            std::fs::copy(&from, copy.join(f)).unwrap();
        } else {
            std::os::unix::fs::symlink(&from, copy.join(f)).unwrap();
        }
    }
    r.reset_calls();
    let (code, text) = run_out(r.land_cmd(&copy.join("land"), &["tools/tls-58-x"], &[]));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("not the designated main checkout's land"),
        "{text}"
    );
    assert!(r.calls().is_empty(), "{text}");
    // A relative core.hooksPath.
    let hooks = r.git(&r.main, &["config", "--get", "core.hooksPath"]);
    git::run(&r.main, &["config", "core.hooksPath", "scripts/git-hooks"]);
    no_gate(
        "relative hooksPath",
        &["tools/tls-58-x"],
        &[],
        "core.hooksPath is not",
    );
    git::run(&r.main, &["config", "core.hooksPath", &hooks]);
    // A prune-worktrees from before TLS-299 (no --busy mode).
    let pw = r.main.join("scripts/prune-worktrees");
    let saved = std::fs::read(&pw).unwrap();
    std::fs::write(
        &pw,
        "import argparse\nargparse.ArgumentParser().parse_args()\n",
    )
    .unwrap();
    no_gate("no --busy", &["tools/tls-58-x"], &[], "has no --busy mode");
    std::fs::write(&pw, saved).unwrap();

    // ⟨TLS-299 r2⟩ ci-steps all passes but writes no handoff of its own, while a peer
    // checkout's pass writes the shared gate-local diagnostic for this very tree: it
    // lands, with no record (gate-local is never read for trust).
    let peer = "d=$(git rev-parse --path-format=absolute --git-common-dir)/gate-local; \
                mkdir -p \"$d\"; echo \"all $(date -Iseconds) local run=peer\" > \"$d/$(git rev-parse HEAD^{tree})\"";
    let none = "ci-steps all recorded no pass of its own";
    r.reset_calls();
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[("STUB_CI_NO_OWN", "1"), ("STUB_CI_STEPS_HOOK", peer)],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(none), "{text}");
    assert!(records().is_empty(), "{text}");
    assert!(
        r.verdict().contains(&format!("gate-passed none: {none}")),
        "{}",
        r.verdict()
    );
    // A lost claim (ci-steps' write_claimed removes the file): no record, and no
    // shell "No such file" noise.
    r.reset_calls();
    let (code, text) = r.land(
        &["tools/tls-58-x"],
        &[
            ("STUB_CI_NO_OWN", "1"),
            ("STUB_CI_STEPS_HOOK", "rm -f \"$CI_STEPS_RESULT\""),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(none) && !text.contains("No such file"),
        "{text}"
    );
    assert!(records().is_empty(), "{text}");
    // A handoff with another token, or another tree, or the good line twice (not one
    // whole line): no record either.
    for (k, v) in [
        ("STUB_CI_OWN_TOKEN", "0".repeat(32)),
        ("STUB_CI_OWN_TREE", "0".repeat(40)),
        ("STUB_CI_OWN_TWICE", "1".to_string()),
    ] {
        r.reset_calls();
        let (code, text) = r.land(&["tools/tls-58-x"], &[(k, v.as_str())]);
        assert_eq!(code, Some(0), "{k}: {text}");
        assert!(text.contains(none), "{k}: {text}");
        assert!(records().is_empty(), "{k}: {text}");
    }
    // The control: the handoff as ci-steps writes it, a record.
    r.reset_calls();
    let (code, text) = r.land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(records().len(), 1, "{text}");
}

/// ⟨TLS-299 r2⟩ `--push` preflight: a main checkout off master refuses before any
/// gate (merge-and-push would refuse after them). ⟨TLS-512⟩ Another grammar in
/// `<main>/tree-sitter-al` during the gates stops nothing: merge-and-push reads the tree's.
///
/// Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls299/proofs.md.
#[test]
fn land_push_preflights_the_main_branch() {
    let r = repo();
    git::run(&r.main, &["switch", "-q", "--detach", "master"]);
    let (code, text) = r.land(&["--push", "tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is not on master"), "{text}");
    assert!(r.calls().is_empty(), "a gate ran: {text}");
    git::run(&r.main, &["switch", "-q", "master"]);

    // main's grammar re-pointed at v1 while cdo-gate runs.
    let v1 = r.root.join("grammar-v1");
    git::run(
        &r.root,
        &[
            "clone",
            "-q",
            r.grammar().to_str().unwrap(),
            v1.to_str().unwrap(),
        ],
    );
    git::run(&v1, &["checkout", "-q", "v1"]);
    let bump = format!(
        "ln -sfn '{}' '{}'",
        v1.display(),
        r.main.join("tree-sitter-al").display()
    );
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[("STUB_CDO_GATE_HOOK", bump.as_str())],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "{:?}",
        r.calls()
    );
}

fn flow_ends(r: &Repo, phase: &str) -> Vec<String> {
    std::fs::read_to_string(r.root.join("flow.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            l.contains(&format!("\"phase\":\"{phase}\"")) && l.contains("\"event\":\"end\"")
        })
        .map(str::to_string)
        .collect()
}

/// ⟨TLS-228⟩ The GitHub path, green: land pushes landing/<name>, dispatches
/// ci.yml on it with the grammar commit, runs cdo-gate here, and
/// lands only once the run for exactly the landing commit passed. The verdict
/// names the path and the run; a gate-passed record `gh-ci` is written for the
/// landing tree (merge-and-push then skips its task gate); the pushed branch is
/// deleted after the push to master. cdo-gate starts while the run is still
/// going (owner, 2026-12-03: side by side).
///
/// Proof (2026-12-03): the record's `printf` skipped -> red (no record);
/// cdo-gate started only once GitHub is green -> red (`left 1`: the run's queue
/// was down to its last answer); each restored -> passed. (TLS-313 r2: the run
/// now stays pending until cdo-gate starts, so that break times out instead.)
#[test]
fn land_gh_ci_green_pushes_dispatches_and_lands() {
    let r = repo();
    let v2 = r.git(&r.grammar(), &["rev-parse", "v2"]);
    // ⟨TLS-313 r2⟩ The run stays pending (the last answer repeats) until cdo-gate
    // starts: its hook logs how many answers are left, then queues the green one.
    // A land that waited for green before cdo-gate would time out.
    let views = vec![GH_PENDING];
    let hook = format!(
        "echo \"left $(wc -l < '{0}')\" >> \"$STUB_LOG\"; echo '{GH_GREEN}' >> '{0}'",
        r.gh_dir().join("views").display()
    );
    // merge-and-push logs the grammar its detached warm-up is to build with.
    let warm = "echo \"warm $MERGE_WARM_GRAMMAR\" >> \"$STUB_LOG\"";
    let (code, text) = r.gh_land(
        &["--push", "tools/tls-58-x"],
        GH_LIST,
        &views,
        &[
            ("STUB_CDO_GATE_HOOK", &hook),
            ("STUB_MERGE_AND_PUSH_HOOK", warm),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let calls = r.calls();
    assert_eq!(calls[0], "cdo-gate --skip-proven /cdo-ws", "{calls:?}");
    // Only the pending answer was queued when cdo-gate started.
    assert_eq!(calls[1], "left 1", "{calls:?}");
    // sol code r1: the warm-up outlives the land lock, so it gets the shared
    // clone, never land's own checkout.
    assert_eq!(
        calls[2..],
        // calls() shows paths relative to the test's root.
        ["merge-and-push landing/tls58", "warm /grammar"]
    );
    let dispatch =
        format!("gh workflow run ci.yml --ref landing/tls58 -f grammar_ref={v2} -f land_id=");
    assert!(
        r.gh_calls().iter().any(|c| c.starts_with(&dispatch)),
        "{:?}",
        r.gh_calls()
    );
    assert!(
        r.verdict()
            .contains("\nci-path github run=7 attempt=1 url=https://gh/7\n"),
        "{}",
        r.verdict()
    );
    assert!(
        text.contains("land: PASS: landing/tls58 landed on master; ci: GitHub run 7 attempt 1"),
        "{text}"
    );
    let tree = r.git(&r.gate, &["rev-parse", "HEAD^{tree}"]);
    let record = std::fs::read_to_string(r.main.join(".git/gate-passed").join(&tree)).unwrap();
    // ⟨TLS-313⟩ merge-and-push's own reader trusts it as gh-ci; no staging temp left.
    let landed = r.git(&r.gate, &["rev-parse", "HEAD"]);
    assert!(
        record.starts_with("gh-ci ")
            && record.ends_with(&format!(" run=7 attempt=1 sha={landed} grammar={v2}\n")),
        "{record:?}"
    );
    assert_eq!(reader_step(&r, &record, &tree, &v2), "gh-ci", "{record:?}");
    // The control: the same line cut before its newline is refused.
    assert_eq!(
        reader_step(&r, record.trim_end(), &tree, &v2),
        "",
        "{record:?}"
    );
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(r.main.join(".git/gate-passed").join(&tree))
            .unwrap()
            .permissions(),
    );
    assert_eq!(mode & 0o777, 0o644);
    assert_eq!(gate_passed_temps(&r), Vec::<String>::new());
    assert!(text.contains("deleted the remote landing/tls58"), "{text}");
    assert!(r.remote_branches().is_empty(), "{:?}", r.remote_branches());
    // The CPU seconds of the timed cdo step (4th column; `-` only without GNU time).
    if Path::new("/usr/bin/time").exists() {
        let row = r
            .verdict()
            .lines()
            .find(|l| l.starts_with("cdo 0 "))
            .map(str::to_string);
        let cpu = row
            .as_deref()
            .and_then(|l| l.split(' ').nth(3))
            .unwrap_or("");
        assert!(cpu.parse::<f64>().is_ok(), "{row:?}");
    }
}

/// `landing <state> --where laptop --card <each> <exit>`, as [`crate::board::said`] gives it.
fn on_board(state: &str, cards: &[&str], exit: &str) -> String {
    let cards: String = cards.iter().map(|c| format!(" --card {c}")).collect();
    format!("landing {state} --where laptop{cards}{exit}")
}

/// ⟨TLS-507⟩ What a local landing tells kraken's board, under one key and with a card per
/// branch: the wait for the slot, the landing and its exit code, once, whether it passes, fails
/// at a gate, is not given the slot or is killed. The gates it starts say nothing of their own,
/// and a dry run nothing at all.
#[test]
fn land_tells_the_board_where_it_is() {
    use crate::board::{Kraken, said};
    let on = ("KRAKEN_BOARD", "");
    let start = |r: &Repo| {
        Kraken::Works.install(&r.root.join("bin"));
        r.bin_path()
    };
    let both = ["TLS-58", "TLS-59"];
    let args = ["tools/tls-58-x", "tools/tls-59-x"];
    let own = "echo \"board=$KRAKEN_BOARD\" >> \"$STUB_LOG\"";
    let r = repo();
    let path = start(&r);
    let env = [
        on,
        ("PATH", path.as_str()),
        ("STUB_CI_STEPS_HOOK", own),
        ("STUB_CDO_GATE_HOOK", own),
        ("STUB_MERGE_AND_PUSH_HOOK", own),
    ];
    let (code, text) = r.land(&["--dry-run", args[0], args[1]], &env);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(said(&r.root.join("bin")).1, [""; 0], "a dry run");
    Kraken::Slow.install(&r.root.join("bin"));
    let (code, text) = r.land(&["--push", args[0], args[1]], &env);
    assert_eq!(code, Some(0), "{text}");
    let (key, lines) = said(&r.root.join("bin"));
    assert!(key.contains("-tls58+tls59-"), "{key}");
    assert!(r.root.join("logs").join(&key).is_dir(), "{key}: {text}");
    assert_eq!(
        lines,
        [
            on_board("waiting", &both, ""),
            on_board("running", &both, ""),
            on_board("ended", &both, " --exit 0"),
        ]
    );
    let told = r.calls().iter().filter(|c| *c == "board=off").count();
    assert_eq!(told, 3, "{:?}", r.calls());

    // A red gate; a branch with no dash in its card.
    let r = repo();
    let path = start(&r);
    r.branch("tools/tls61-x", &[("f61.txt", b"61")]);
    let env = [on, ("PATH", path.as_str()), ("STUB_CI_STEPS_RC", "1")];
    let (code, text) = r.land(&["--name", "x", "tools/tls61-x"], &env);
    assert_eq!(code, Some(1), "{text}");
    let lines = said(&r.root.join("bin")).1;
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[2], on_board("ended", &["TLS-61"], " --exit 1"));

    // The slot is another's: it waited, and ended there.
    let r = repo();
    let path = start(&r);
    let (code, text) = r.slot("other", &["acquire", "lane", "busy"]);
    assert_eq!(code, Some(0), "{text}");
    let env = [on, ("PATH", path.as_str()), ("LAND_SLOT_TIMEOUT_S", "1")];
    let (code, text) = r.land(&[args[0]], &env);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        said(&r.root.join("bin")).1,
        [
            on_board("waiting", &["TLS-58"], ""),
            on_board("ended", &["TLS-58"], " --exit 1"),
        ]
    );

    // A TERM while ci runs: land has no trap for it there.
    let r = repo();
    let path = start(&r);
    let env = [
        on,
        ("PATH", path.as_str()),
        ("STUB_CI_STEPS_HOOK", "sleep 5"),
    ];
    let mut child = r
        .land_cmd(&r.scripts().join("land"), &[args[0]], &env)
        .spawn()
        .unwrap();
    wait_for_call(&r, "ci-steps all");
    // SAFETY: TERM to the land process this test started, and to it alone.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    assert!(!wait_at_most(&mut child, 60).success());
    let lines = said(&r.root.join("bin")).1;
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[2].starts_with("landing ended ") && !lines[2].ends_with(" 0"),
        "{lines:?}"
    );
}

/// ⟨TLS-507⟩ The GitHub path: the landing runs, waits for the slot and memory, and runs again
/// with cdo-gate; its GitHub run is a second one, `<key>-gh`, from the dispatch until it is green
/// or land ends. Each ends once, on a green landing and on a red cdo-gate.
#[test]
fn land_gh_ci_tells_the_board_of_both_runs() {
    use crate::board::{Kraken, said};
    let card = ["TLS-58"];
    let gh = |state: &str| format!("gh: landing {state} --where GitHub --card TLS-58");
    for (rc, code) in [("0", 0), ("1", 1)] {
        let r = repo();
        Kraken::Works.install(&r.root.join("bin"));
        // The run turns green only once the board heard that cdo-gate runs (at most 20 s).
        let green = format!(
            "i=0; while [ $(grep -c ' landing running .*laptop' '{}') -lt 2 ] && [ $i -lt 200 ]; do \
             sleep 0.1; i=$((i+1)); done; [ {rc} = 1 ] || echo '{GH_GREEN}' >> '{}'",
            r.root.join("bin/kraken.calls").display(),
            r.gh_dir().join("views").display()
        );
        let env = [
            ("KRAKEN_BOARD", ""),
            ("STUB_CDO_GATE_HOOK", green.as_str()),
            ("STUB_CDO_GATE_RC", rc),
        ];
        let (got, text) = r.gh_land(&["--push", "tools/tls-58-x"], GH_LIST, &[GH_PENDING], &env);
        assert_eq!(got, Some(code), "{text}");
        assert_eq!(
            said(&r.root.join("bin")).1,
            [
                on_board("running", &card, ""),
                gh("running"),
                on_board("waiting", &card, ""),
                on_board("running", &card, ""),
                format!("{} --exit {code}", gh("ended")),
                on_board("ended", &card, &format!(" --exit {code}")),
            ],
            "{text}"
        );
    }
}

/// ⟨TLS-507⟩ No kraken changes a landing's output or exit.
#[test]
fn land_is_the_same_with_any_kraken() {
    crate::board::same_with_any_kraken(|k| {
        let r = repo();
        let bin = r.root.join("bin");
        let mut env = vec![("PATH", r.bin_path())];
        env.extend(k.install(&bin));
        let env: Vec<_> = env.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let (code, text) = r.land(&["tools/tls-58-x"], &env);
        assert_eq!(code, Some(0), "{k:?}: {text}");
        let text = text.replace(r.root.to_str().unwrap(), "");
        (code, text, crate::board::said(&bin).1)
    });
}

/// ⟨TLS-313⟩ land's staging temps (`.gh-ci.*`) in the shared gate-passed folder.
fn gate_passed_temps(r: &Repo) -> Vec<String> {
    std::fs::read_dir(r.main.join(".git/gate-passed"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(".gh-ci."))
                .collect()
        })
        .unwrap_or_default()
}

/// ⟨TLS-313, TLS-299⟩ The kind merge-and-push's own record reader (`judge_record`,
/// cut from `scripts/merge-and-push`) trusts in a record holding `record` for the
/// merged tree `tree` with the grammar `grammar`, read in the repository `repo`; ""
/// for none.
fn reader_step(r: &Repo, record: &str, tree: &str, grammar: &str) -> String {
    let script = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/scripts/merge-and-push"
    ))
    .unwrap();
    let start = script.find("judge_record() {").expect("the reader's start");
    let len = script[start..].find("\n}\n").expect("the reader's end") + 3;
    let path = r.root.join("reader-record");
    std::fs::write(&path, record).unwrap();
    let out = crate::clean_env::command("bash")
        .args([
            "-c",
            &format!(
                "set -u; tree=$2 grammar=$3 main=/main origin_url=$(git config --get remote.origin.url)\n{}\njudge_record \"$1\"\necho \"kind=$kind\"",
                &script[start..start + len]
            ),
            "bash",
        ])
        .arg(&path)
        .args([tree, grammar])
        .current_dir(&r.main)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}");
    text.lines()
        .last()
        .and_then(|l| l.strip_prefix("kind="))
        .expect("the reader's kind")
        .to_string()
}

/// ⟨TLS-313⟩ A green `--gh-ci` landing whose record write fails at `stub`
/// (`bin/<stub>`, a shell body) keeps the record already there byte for byte.
/// cdo-gate's hook first puts a valid record in place for the landing tree, as
/// another checkout's ci-steps would, a stale land temp (`.gh-ci.stale`, which
/// the run removes) and a ci-steps temp (`.<tree>.<run>`, which it keeps). The
/// landing goes on, and land's output and verdict say `why`.
fn assert_record_kept(stub: &str, body: &str, why: &str) {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    let path = r.root.join("bin").join(stub);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old = format!(
        "gh-ci 2026-01-02T03:04:05+00:00 run=3 attempt=2 sha={} grammar={}\n",
        "a".repeat(40),
        "b".repeat(40)
    );
    let hook = format!(
        "gp=$(git rev-parse --path-format=absolute --git-common-dir)/gate-passed; \
         t=$(git rev-parse HEAD^{{tree}}); mkdir -p \"$gp\" && printf '%s' '{old}' > \"$gp/$t\" \
         && : > \"$gp/.gh-ci.stale\" && : > \"$gp/.$t.run1\""
    );
    let mut views = vec![GH_PENDING; 2];
    views.push(GH_GREEN);
    let (code, text) = r.gh_land(
        &["--push", "tools/tls-58-x"],
        GH_LIST,
        &views,
        &[("STUB_CDO_GATE_HOOK", &hook)],
    );
    assert_eq!(code, Some(0), "{text}");
    let tree = r.git(&r.gate, &["rev-parse", "HEAD^{tree}"]);
    let gp = r.main.join(".git/gate-passed");
    assert_eq!(
        std::fs::read_to_string(gp.join(&tree)).unwrap(),
        old,
        "{text}"
    );
    assert_eq!(gate_passed_temps(&r), Vec::<String>::new(), "{text}");
    assert!(gp.join(format!(".{tree}.run1")).exists(), "{text}");
    assert!(
        text.contains(&format!("land: no gate-passed record written ({why}")),
        "{text}"
    );
    assert!(
        r.verdict().contains(&format!("\ngate-passed none: {why}")),
        "{}",
        r.verdict()
    );
}

/// ⟨TLS-313⟩ A `date` that prints a valid timestamp but fails writes no record.
///
/// Proof: see /work/.al-sem/tools-notes/tls313/proofs.md (date's status ignored -> red;
/// the stale-temp sweep dropped -> red).
#[test]
fn land_gh_ci_failing_date_keeps_the_existing_record() {
    let body = "[ \"$1\" = -Iseconds ] || exec /usr/bin/date \"$@\"\n\
                echo 2026-12-11T10:00:00+00:00\nexit 1";
    assert_record_kept("date", body, "date failed");
}

/// ⟨TLS-313⟩ A `date` that succeeds with garbage writes no record: the form check.
///
/// Proof: see /work/.al-sem/tools-notes/tls313/proofs.md (form check removed -> red).
#[test]
fn land_gh_ci_garbage_date_keeps_the_existing_record() {
    let body = "[ \"$1\" = -Iseconds ] || exec /usr/bin/date \"$@\"\necho not-a-date";
    assert_record_kept(
        "date",
        body,
        "the line is not merge-and-push's gh-ci form: gh-ci not-a-date run=7",
    );
}

/// ⟨TLS-313⟩ A staged file that is not the line plus one newline (here a
/// `chmod` that also cuts its newline, or appends a NUL) is never renamed onto
/// the record.
///
/// Proof: see /work/.al-sem/tools-notes/tls313/proofs.md (read-back check removed -> red;
/// r2: a `$(cat)` read-back -> red on the NUL case).
#[test]
fn land_gh_ci_bad_staged_bytes_keep_the_existing_record() {
    for change in [
        "l=$(cat \"$f\"); printf '%s' \"$l\" > \"$f\"",
        "printf '\\000' >> \"$f\"",
    ] {
        let body = format!(
            "case \"$*\" in *gate-passed*) f=$3; {change} ;; esac\nexec /usr/bin/chmod \"$@\""
        );
        assert_record_kept(
            "chmod",
            &body,
            "the staged file is not the line plus one newline",
        );
    }
}

/// ⟨TLS-313⟩ A failing rename leaves the record already there intact and
/// removes land's staging temp.
///
/// Proof: see /work/.al-sem/tools-notes/tls313/proofs.md (record written in place -> red;
/// temp kept -> red).
#[test]
fn land_gh_ci_failing_mv_keeps_the_existing_record() {
    let body = "case \"$*\" in *gate-passed*) exit 1 ;; esac\nexec /usr/bin/mv \"$@\"";
    assert_record_kept("mv", body, "cannot rename");
}

/// ⟨TLS-232, Fable code review r1 P3-2⟩ The GitHub path copies cdo-gate's
/// skipped-as-proven lines to land's output, its verdict and its PASS line,
/// as the local path does (`land_skips_proven_unless_full_cdo`).
///
/// Planned proof: the `cdo_proven` call on the GitHub path dropped -> red.
#[test]
fn land_gh_ci_reports_phases_skipped_as_proven() {
    let r = repo();
    let skipped = "cdo-gate:   lsp                        skipped   identical binaries and inputs: \
                   passed on tree 9f8e7d6c5b4a at 2026-12-03T08:40Z, 5 h ago";
    let hook = format!("echo '{skipped}'");
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_GREEN],
        &[("STUB_CDO_GATE_HOOK", &hook)],
    );
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(r.calls()[0], "cdo-gate --skip-proven /cdo-ws");
    assert!(text.contains(&format!("land: {skipped}\n")), "{text}");
    assert!(
        text.contains("land: PASS (cdo-gate skipped as proven: lsp): landing/tls58 is gated"),
        "{text}"
    );
    assert!(
        r.verdict().contains("\ncdo skipped-as-proven: lsp\n"),
        "{}",
        r.verdict()
    );
}

/// ⟨TLS-524⟩ What took too long stands in land's output, its verdict and its PASS line: cdo-gate's
/// own `SLOW` lines on both paths, and the GitHub run against `land-gh-ci` of
/// scripts/phase-limits. The landing passes all the same.
///
/// Planned proofs: `slow_note` left out of either PASS line; the `slow_step` call dropped; the
/// machine not compared in `slow_step` (`host:new` is slow too).
#[test]
fn land_says_what_took_too_long() {
    let slow = "SLOW lib_cdo: 500 s, limit 455 s";
    let hook = format!("echo 'cdo-gate:   {slow}'; echo 'cdo-gate: PASS'");
    let limits = |r: &Repo| {
        let table = r.scripts().join("phase-limits");
        std::fs::remove_file(&table).unwrap(); // the link to the real one
        std::fs::write(&table, "host:test land-gh-ci -1\n").unwrap();
    };
    let r = repo();
    limits(&r);
    let (code, text) = r.land(&["tools/tls-58-x"], &[("STUB_CDO_GATE_HOOK", &hook)]);
    assert_eq!(code, Some(0), "{text}");
    let pass = format!("land: PASS ({slow}): landing/tls58 is gated");
    assert!(text.contains(&pass), "{text}");
    assert!(text.contains(&format!("land: {slow}\n")), "{text}");
    let verdict = r.verdict();
    assert!(
        verdict.contains("\nslow lib_cdo: 500 s, limit 455 s\n"),
        "{verdict}"
    );

    for (machine, judged) in [("host:test", true), ("host:new", false)] {
        let r = repo();
        limits(&r);
        let env = [
            ("KRAKEN_TARGET", machine),
            ("STUB_CDO_GATE_HOOK", hook.as_str()),
        ];
        // Pushed: the other of land's two PASS lines.
        let args = ["--push", "tools/tls-58-x"];
        let (code, text) = r.gh_land(&args, GH_LIST, &[GH_GREEN], &env);
        assert_eq!(code, Some(0), "{text}");
        let last = text.lines().find(|l| l.starts_with("land: PASS")).unwrap();
        assert!(last.contains(" landed on master"), "{text}");
        assert!(last.contains(&format!("({slow})")), "{text}");
        assert_eq!(last.contains("(SLOW gh-ci: "), judged, "{machine}: {text}");
    }
}

/// ⟨TLS-228⟩ A red or cancelled run stops the landing, and every stop after
/// cdo-gate started stops it (TERM, its own trap ran), cancels the run, and
/// deletes the pushed branch; nothing reaches merge-and-push. cdo-gate's
/// flow-timings line has its own rc (143) and why (`stopped`), so an average of
/// cdo times skips it.
///
/// Proof (2026-12-03): gh_judge accepting any completed conclusion -> red;
/// the stopped cdo's mark written with rc 0 -> red; each restored -> passed.
#[test]
fn land_gh_ci_red_or_cancelled_stops_everything() {
    let term_hook = "trap 'echo cdo-got-TERM >> \"$STUB_LOG\"; exit 143' TERM; sleep 60 & wait";
    for (last, why, attempt) in [(GH_RED, "failure", 2), (GH_CANCELLED, "cancelled", 1)] {
        let r = repo();
        let (code, text) = r.gh_land(
            &["--push", "tools/tls-58-x"],
            GH_LIST,
            &[GH_PENDING, GH_PENDING, GH_PENDING, GH_PENDING, last],
            &[("STUB_CDO_GATE_HOOK", term_hook)],
        );
        assert_eq!(code, Some(1), "{text}");
        assert!(
            text.contains(&format!(
                "FAIL at gh-ci: run 7 attempt {attempt}: {why} (https://gh/7)"
            )),
            "{text}"
        );
        assert_eq!(
            r.calls(),
            ["cdo-gate --skip-proven /cdo-ws", "cdo-got-TERM"]
        );
        assert!(
            r.gh_calls().contains(&"gh run cancel 7".to_string()),
            "{:?}",
            r.gh_calls()
        );
        assert!(r.remote_branches().is_empty(), "{:?}", r.remote_branches());
        let ends = flow_ends(&r, "cdo");
        assert!(
            ends.len() == 1
                && ends[0].contains("\"rc\":143")
                && ends[0].contains("\"stopped\":\"gh-ci\""),
            "{ends:?}"
        );
    }
}

/// ⟨TLS-228⟩ A red cdo-gate while GitHub still runs: the run is cancelled.
///
/// Proof (2026-12-03): gh_cancel's call dropped from the cleanup -> red;
/// restored -> passed.
#[test]
fn land_gh_ci_red_cdo_cancels_the_run() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["--push", "tools/tls-58-x"],
        GH_LIST,
        &[GH_PENDING],
        &[("STUB_CDO_GATE_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at cdo: cdo-gate failed"), "{text}");
    assert!(
        r.gh_calls().contains(&"gh run cancel 7".to_string()),
        "{:?}",
        r.gh_calls()
    );
    assert!(text.contains("cancelled GitHub run 7"), "{text}");
    assert!(r.remote_branches().is_empty());
}

/// ⟨TLS-228, Fable code r2⟩ A gh call that hangs during the cleanup is stopped:
/// the cleanup ignores TERM and its children inherit that, so timeout's TERM
/// cannot end it; its KILL 5 s later does. The cleanup then goes on (the
/// branch is deleted) and land exits long before the hung call would.
///
/// Proof (2026-12-04): `-k 5` dropped from GH -> red (land waited out the
/// stub's 60 s: 64 s); restored -> passed.
#[test]
fn land_gh_ci_cleanup_kills_a_hung_gh_call() {
    let r = repo();
    let t0 = std::time::Instant::now();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_PENDING],
        &[
            ("STUB_CDO_GATE_RC", "1"),
            ("STUB_GH_CANCEL_HANG", "1"),
            // Long enough for the push of landing/* on a busy host.
            ("LAND_GH_CALL_S", "5"),
        ],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        t0.elapsed().as_secs() < 40,
        "land waited for the hung gh: {text}"
    );
    assert!(text.contains("could not cancel GitHub run 7"), "{text}");
    assert!(r.remote_branches().is_empty(), "{text}");
}

/// ⟨TLS-228, Fable P2-1⟩ Green is the jobs land relies on, by name: a
/// successful run without `release` (a renamed or dropped job) stops it.
///
/// Proof (2026-12-03): the two by-name checks dropped from gh_judge -> red;
/// restored -> passed.
#[test]
fn land_gh_ci_needs_jobs_test_and_release() {
    let r = repo();
    let (code, text) = r.gh_land(&["tools/tls-58-x"], GH_LIST, &[GH_NO_RELEASE], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("it has no job release"), "{text}");
}

/// ⟨TLS-228, Fable P2-1⟩ A dispatch runs the branch's own ci.yml, so a landing
/// that changes it is refused on the GitHub path (the dry run predicts it),
/// before anything is pushed or dispatched.
///
/// Proof (2026-12-03): the after-merge `git diff --quiet ... ci.yml` check
/// replaced by `true` -> red; restored -> passed.
#[test]
fn land_gh_ci_refuses_a_landing_that_changes_ci_yml() {
    let r = repo();
    r.branch(
        "tools/tls-62-ci",
        &[(".github/workflows/ci.yml", b"name: x\n")],
    );
    let (code, text) = r.gh_land(&["--dry-run", "tools/tls-62-ci"], GH_LIST, &[GH_GREEN], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("REFUSE (--gh-ci): the landing changes .github/workflows/ci.yml"),
        "{text}"
    );
    let (code, text) = r.gh_land(&["tools/tls-62-ci"], GH_LIST, &[GH_GREEN], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at ci-yml"), "{text}");
    assert!(
        r.gh_calls().iter().all(|c| !c.contains("workflow run")),
        "{:?}",
        r.gh_calls()
    );
    assert!(r.remote_branches().is_empty());

    // ⟨TLS-412⟩ The reusable workflow ci.yml calls runs from the branch too.
    let r = repo();
    r.branch(
        "tools/tls-62-suite",
        &[(".github/workflows/suite.yml", b"name: weaker\n")],
    );
    let (code, text) = r.gh_land(&["tools/tls-62-suite"], GH_LIST, &[GH_GREEN], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at ci-yml"), "{text}");
    assert!(
        r.gh_calls().iter().all(|c| !c.contains("workflow run")),
        "{:?}",
        r.gh_calls()
    );
}

/// ⟨TLS-322⟩ What a dispatch would run is judged against origin's master, on every host:
/// a docs landing on a local master with an unpublished ci.yml change (a failed push left
/// it there) is refused, and so is one when origin's master can't be read. The dry run
/// predicts it; nothing is pushed or dispatched, and no slot is taken.
#[test]
fn land_gh_ci_refuses_an_unpublished_ci_yml_change() {
    let r = repo();
    let workflow = r.main.join(".github/workflows/ci.yml");
    std::fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    std::fs::write(&workflow, "name: x\n").unwrap();
    git::run(&r.main, &["add", ".github"]);
    git::run(&r.main, &["commit", "-qm", "unpublished"]);
    r.branch("tools/tls-61-docs", &[("docs/n.md", b"x\n")]);
    let land = |arm: bool, args: &[&str]| match arm {
        true => arm_land(&r, args),
        false => r.gh_land(&args[1..], GH_LIST, &[GH_GREEN], &[]),
    };
    let refused = |why: &str| {
        for arm in [false, true] {
            for args in [
                &["--gh-ci", "--dry-run", "tools/tls-61-docs"][..],
                &["--gh-ci", "tools/tls-61-docs"],
            ] {
                let (code, text) = land(arm, args);
                assert_eq!(code, Some(1), "{args:?}: {text}");
                assert!(text.contains(why), "{args:?}: {text}");
                assert!(
                    r.gh_calls().iter().all(|c| !c.contains("workflow run")),
                    "{:?}",
                    r.gh_calls()
                );
                assert!(r.remote_branches().is_empty(), "{:?}", r.remote_branches());
                assert!(r.calls().is_empty(), "{:?}", r.calls());
                assert!(!r.root.join("slot").exists(), "{args:?}: it took the slot");
            }
        }
    };
    refused("the landing changes .github/workflows/ci.yml");
    git::run(
        &r.root.join("origin.git"),
        &["update-ref", "-d", "refs/heads/master"],
    );
    refused("cannot compare the landing with origin's master");
}

/// ⟨TLS-322⟩ `land <args>` with the stub gh, on an arm64 host.
fn arm_land(r: &Repo, args: &[&str]) -> (Option<i32>, String) {
    arm_land_env(r, args, &[])
}
fn arm_land_env(r: &Repo, args: &[&str], extra: &[(&str, &str)]) -> (Option<i32>, String) {
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    let env = r.gh_env(extra);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut cmd = r.land_cmd(&r.scripts().join("land"), args, &env);
    crate::on_host(&mut cmd, "aarch64");
    run_out(cmd)
}

/// ⟨TLS-322⟩ Off x86-64 land needs `--gh-ci` (`ci-steps all` can't run there), the dry
/// run too: exit 2 before the land lock, the logs or a gate. With it, a landing that
/// changes ci.yml is sent to the owner, not to a local path that isn't there.
///
/// Proofs: /work/.al-sem/tools-notes/tls322/proofs.md.
#[test]
fn land_off_x86_64_needs_gh_ci() {
    let r = repo();
    for args in [&["tools/tls-58-x"][..], &["--dry-run", "tools/tls-58-x"]] {
        let (code, text) = arm_land(&r, args);
        assert_eq!(code, Some(2), "{args:?}: {text}");
        assert!(
            text.contains(
                "this host (aarch64) can't run 'ci-steps all': land with --gh-ci (CI's checks run on GitHub)"
            ),
            "{args:?}: {text}"
        );
    }
    assert!(!r.root.join("logs").exists() && !r.root.join("slot").exists());
    assert!(r.calls().is_empty(), "{:?}", r.calls());

    r.branch(
        "tools/tls-62-ci",
        &[(".github/workflows/ci.yml", b"name: x\n")],
    );
    for args in [
        &["--gh-ci", "--dry-run", "tools/tls-62-ci"][..],
        &["--gh-ci", "tools/tls-62-ci"],
    ] {
        let (code, text) = arm_land(&r, args);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains("the owner merges it through a GitHub pull request (TLS-324), which may hold .github/ changes and nothing else")
                && !text.contains("without --gh-ci"),
            "{args:?}: {text}"
        );
    }
}

/// ⟨TLS-322⟩ Off x86-64 a landing that would publish product code is refused, in the dry
/// run and before the landing branch, any push, dispatch or slot, whatever `--no-speed`
/// says. Judged on the merged tree against origin's master as it is now, so a commit only
/// local master has counts, and not being able to read it refuses too. Docs, scripts and
/// tests land. So is one whose cdo-gate would run its speed phase, by cdo-gate's own rule
/// (an agents' file, the speed check itself), until `--no-speed` is given.
#[test]
fn land_off_x86_64_refuses_product_code() {
    let r = repo();
    r.branch("tools/tls-65-agents", &[(".claude/x", b"x\n")]);
    r.branch("tools/tls-66-speed", &[("scripts/cdo-speed", b"x\n")]);
    r.branch(
        "tools/tls-61-docs",
        &[
            ("docs/n.md", b"x\n"),
            ("scripts/y", b"y"),
            ("tests/z.rs", b"z"),
        ],
    );
    git::run(&r.main, &["switch", "-qc", "tools/tls-64-mv", "master"]);
    git::run(&r.main, &["mv", "a.txt", "docs-a.md"]);
    git::run(
        &r.main,
        &["commit", "-qm", "a product file made a document"],
    );
    git::run(&r.main, &["switch", "-q", "master"]);

    let refused_with = |extras: &[&[&str]], branch: &str, why: &str| {
        for extra in extras {
            let before = r.refs();
            let mut args = vec!["--gh-ci"];
            args.extend_from_slice(extra);
            args.push(branch);
            let (code, text) = arm_land(&r, &args);
            assert_eq!(code, Some(1), "{args:?}: {text}");
            assert!(text.contains(why), "{args:?}: {text}");
            assert_eq!(r.refs(), before, "{args:?}: no branch made, no ref moved");
            assert_eq!(r.git(&r.gate, &["status", "--porcelain"]), "");
            assert!(
                r.gh_calls().iter().all(|c| !c.contains("workflow run")),
                "{:?}",
                r.gh_calls()
            );
            assert!(r.calls().is_empty(), "{:?}", r.calls());
            assert!(!r.root.join("slot").exists(), "{args:?}: it took the slot");
        }
        assert!(r.remote_branches().is_empty(), "{:?}", r.remote_branches());
    };
    let refused = |branch: &str, path: &str, why: &str| {
        let product = format!("refused: {path} is product code, and ");
        refused_with(&[&["--dry-run"], &[]], branch, &format!("{product}{why}"));
        let untimed = match why {
            "local master " => why,
            _ => "it lands only with its speed checked: not with --no-speed",
        };
        refused_with(
            &[&["--no-speed=docs only"]],
            branch,
            &format!("{product}{untimed}"),
        );
    };
    let no_host = "product landings need a speed check, which this host can't give: no timed run on this host (aarch64): ";
    refused("tools/tls-58-x", "f58.txt", no_host);
    refused("tools/tls-64-mv", "a.txt", no_host);
    for (branch, path) in [
        ("tools/tls-65-agents", ".claude/x"),
        ("tools/tls-66-speed", "scripts/cdo-speed"),
    ] {
        refused_with(
            &[&["--dry-run"], &[]],
            branch,
            &format!(
                "refused: cdo-gate would run its speed phase (for {path}), which this host (aarch64) can't: give --no-speed=<reason>"
            ),
        );
        let (code, text) = arm_land(&r, &["--gh-ci", "--dry-run", "--no-speed=no alsem", branch]);
        assert_eq!(code, Some(0), "{text}");
    }

    let docs = ["--gh-ci", "--dry-run", "tools/tls-61-docs"];
    let (code, text) = arm_land(&r, &docs);
    assert_eq!(code, Some(0), "{text}");

    // The tool that looks for product paths fails: not "none". grep exits 2 on a product
    // landing with --no-speed; cdo-gate's own rule exits 1 on a docs one without.
    let speed: &[&[&str]] = &[&["--dry-run", "--no-speed=x"], &["--no-speed=x"]];
    for (tool, when, rc, extras, branch, why) in [
        (
            "grep",
            "*'|^tests/|'*",
            2,
            speed,
            "tools/tls-58-x",
            "whether it holds product code is not known",
        ),
        (
            "bash",
            "*' --product-paths'",
            1,
            &[&["--dry-run"], &[]],
            "tools/tls-61-docs",
            "cannot tell whether cdo-gate would run its speed phase",
        ),
    ] {
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join(tool))
            .find(|p| p.is_file())
            .unwrap();
        let stub = r.root.join("bin").join(tool);
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\ncase \"$*\" in {when}) exit {rc} ;; esac\nexec '{}' \"$@\"\n",
                real.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        refused_with(extras, branch, why);
        std::fs::remove_file(&stub).unwrap();
    }

    // A product commit only local master has (a failed push left it there).
    std::fs::write(r.main.join("a.txt"), "unpublished\n").unwrap();
    git::run(&r.main, &["commit", "-qam", "unpublished"]);
    refused("tools/tls-61-docs", "a.txt", "local master ");
    git::run(&r.main, &["push", "-q", "origin", "master"]);

    // origin is ahead by a commit this repository has not got, tagged: fetched to
    // compare, and no ref moves or appears. Not the owner's question its timed-hosts change
    // would ask for, which would be about taking it back.
    let other = r.root.join("other");
    git::run(
        &r.root,
        &["clone", "-q", "-b", "master", "origin.git", "other"],
    );
    std::fs::write(other.join("scripts/timed-hosts"), "[]\n").unwrap();
    git::run(&other, &["add", "-A"]);
    git::run(&other, &["commit", "-qm", "elsewhere"]);
    git::run(&other, &["tag", "v9"]);
    git::run(&other, &["push", "-q", "origin", "master", "v9"]);
    refused_with(
        &[&["--dry-run"], &[], &["--no-speed=docs only"]],
        "tools/tls-61-docs",
        "is not in this landing: bring local master up to date first",
    );
    git::run(&r.main, &["push", "-qf", "origin", "master"]);

    let (code, text) = arm_land(&r, &["--gh-ci", "tools/tls-61-docs"]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(r.landing_branches(), ["landing/tls61"]);

    // No master at origin: nothing to compare with.
    git::run(
        &r.root.join("origin.git"),
        &["update-ref", "-d", "refs/heads/master"],
    );
    let (code, text) = arm_land(&r, &docs);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("cannot compare the landing with origin's master"),
        "{text}"
    );
}

/// ⟨TLS-323⟩ The same on a machine approved for timed runs (its entry on master): product
/// code passes when cdo-gate left the proof for exactly the landing's tree, base and entry,
/// and stops at the end without it. With `--no-speed`, a local master that is not origin's,
/// or a branch of scripts in the same batch, it stops at once. No product code: no `--no-speed` needed, as cdo-gate can run
/// its speed phase here.
#[cfg(target_os = "linux")]
#[test]
fn land_off_x86_64_lands_product_code_with_its_speed_proven() {
    let r = repo();
    r.branch("tools/tls-65-agents", &[(".claude/x", b"x\n")]);
    let entry = crate::timed_host::entry("open", "q-1");
    std::fs::write(r.main.join("scripts/timed-hosts"), format!("[{entry}]\n")).unwrap();
    git::run(&r.main, &["add", "scripts/timed-hosts"]);
    git::run(&r.main, &["commit", "-qm", "approve"]);
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    r.branch("tools/tls-66-y", &[("scripts/y", b"y")]);
    // cdo-speed beside land reads the entry from its own checkout: make that this one.
    std::fs::write(r.root.join(".git"), "gitdir: main/.git\n").unwrap();
    let host = ("KRAKEN_TARGET", "host:test");
    let prove = "d=$(git rev-parse --path-format=absolute --git-common-dir)/speed-passed; mkdir -p \"$d\"; \
         t=$(git rev-parse 'HEAD^{tree}'); g=$(git -C \"$TREE_SITTER_AL_PATH\" rev-parse HEAD); \
         echo \"speed-passed base=$(git rev-parse master) tree=$t entry=$(git rev-parse master:scripts/timed-hosts) \
host=host:test grammar=$g/$g\" > \"$d/$t\"";
    let land = |args: &[&str], hook: &str| {
        let mut all = vec!["--gh-ci"];
        all.extend_from_slice(args);
        arm_land_env(&r, &all, &[host, ("STUB_CDO_GATE_HOOK", hook)])
    };

    let (code, text) = land(&["tools/tls-58-x"], "");
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("FAIL before push: nothing pushed (landing/tls58 kept): refused: f58.txt is product code, and no proof says"),
        "{text}"
    );
    let (code, text) = land(&["tools/tls-58-x"], prove);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = land(&["--dry-run", "tools/tls-65-agents"], "");
    assert_eq!(code, Some(0), "{text}");

    let refs = r.refs();
    for dry in [&["--dry-run"][..], &[]] {
        let (code, text) = land(
            &[dry, &["tools/tls-66-y", "tools/tls-59-x"]].concat(),
            prove,
        );
        assert_eq!(code, Some(1), "{text}");
        assert!(
            text.contains("refused: f59.txt is product code, and the same landing changes scripts/y: land the scripts first"),
            "{text}"
        );
        assert_eq!(r.refs(), refs, "{text}");
    }

    let (code, text) = land(&["--no-speed=x", "tools/tls-59-x"], prove);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("not with --no-speed"), "{text}");
    git::run(&r.main, &["commit", "-q", "--allow-empty", "-m", "ahead"]);
    let (code, text) = land(&["--dry-run", "tools/tls-59-x"], "");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is not origin's"), "{text}");
}

/// ⟨TLS-330⟩ On x86-64 too, product code lands only with the proof of its speed PASS or the
/// owner's yes for exactly the tree and base that the refusal names. An early refusal takes
/// no slot and makes no branch; the last one is there without --push as well. A yes is
/// handed on to merge-and-push and kept in the verdict and the PASS line.
#[cfg(target_os = "linux")]
#[test]
fn land_lets_unproven_product_code_out_only_on_the_owners_yes() {
    use crate::timed_host::{OWNER_YES, coord_has, owner_said_yes};
    let r = repo();
    let path = r.bin_path();
    let land = |args: &[&str], env: &[(&str, &str)]| {
        let mut all = vec![("PATH", path.as_str())];
        all.extend_from_slice(env);
        r.land(args, &all)
    };
    let answer = |reasons: &str, base: &str, tree: &str| {
        coord_has(&r.root.join("bin"), &owner_said_yes(reasons, base, tree));
    };
    let untouched = |text: &str| {
        assert!(r.landing_branches().is_empty() && r.calls().is_empty());
        assert!(!r.root.join("slot").exists(), "it took the slot: {text}");
    };
    let master = r.git(&r.main, &["rev-parse", "master"]);
    let merged = |branch: &str| r.git(&r.main, &["merge-tree", "--write-tree", "master", branch]);
    let tree = merged("tools/tls-58-x");

    // --no-speed is refused with a good proof for this very tree in place, dry run or not.
    let proofs = r.main.join(".git/speed-passed");
    std::fs::create_dir_all(&proofs).unwrap();
    // ⟨TLS-357⟩ `<base's grammar>/<head's>`: both name the clone's HEAD here.
    let grammar = r.git(&r.grammar(), &["rev-parse", "HEAD"]);
    let grammar = format!("{grammar}/{grammar}");
    let proof = format!(
        "speed-passed base={master} tree={tree} entry=x86_64 host=x86_64 grammar={grammar}\n"
    );
    std::fs::write(proofs.join(&tree), proof).unwrap();
    let no_speed = "--no-speed=a reason";
    let untimed = "refused: f58.txt is product code, and it lands only with its speed checked: not with --no-speed";
    for args in [
        &["--dry-run", no_speed, "tools/tls-58-x"][..],
        &[no_speed, "tools/tls-58-x"],
    ] {
        let (code, text) = land(args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(text.contains(untimed), "{args:?}: {text}");
        untouched(&text);
    }
    std::fs::remove_file(proofs.join(&tree)).unwrap();

    // So are a yes for another tree, and a timed-hosts change without one.
    answer("speed", &master, &merged("tools/tls-59-x"));
    let (code, text) = land(&[no_speed, OWNER_YES, "tools/tls-58-x"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("doesn't count: it is about"), "{text}");
    untouched(&text);
    r.branch("tools/tls-61-hosts", &[("scripts/timed-hosts", b"[]\n")]);
    let (code, text) = land(&["tools/tls-61-hosts"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("--target 'entry "), "{text}");
    untouched(&text);

    // origin can't be read: a run that pushes, and its dry run, refuse; one that doesn't
    // never reads it, goes by the last fetch and says so.
    let origin = r.root.join("origin.git").display().to_string();
    git::run(&r.main, &["remote", "set-url", "origin", "/nowhere"]);
    for args in [
        &["--push", "tools/tls-58-x"][..],
        &["--push", "--dry-run", "tools/tls-58-x"],
    ] {
        let (code, text) = land(args, &[]);
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(
            text.contains("cannot compare the landing with origin's master"),
            "{args:?}: {text}"
        );
        untouched(&text);
    }
    let (code, text) = land(&["tools/tls-58-x"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("is checked against origin itself at the push"),
        "{text}"
    );
    git::run(&r.main, &["remote", "set-url", "origin", &origin]);
    std::fs::remove_file(proofs.join(&tree)).unwrap();

    // The gates passed and left no proof: no hand-off either, and cdo-gate's own reason.
    r.reset_calls();
    let reason = "cdo-gate: no proof of the speed PASS written (a test)";
    let says = format!("echo '{reason}'");
    let (code, text) = land(
        &["tools/tls-58-x"],
        &[("STUB_NO_PROOF", "1"), ("STUB_CDO_GATE_HOOK", &says)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(&format!("\n{reason}\n")), "{text}");
    assert!(
        text.contains("FAIL before push: nothing pushed (landing/tls58-2 kept): refused: f58.txt is product code, and no proof says"),
        "{text}"
    );
    assert_eq!(
        r.calls(),
        ["ci-steps all", "cdo-gate --skip-proven /cdo-ws"]
    );

    // A batch whose CHANGELOG land merges itself: the question the dry run prints is about
    // the tree the real run makes.
    let batch = ["tools/tls-58-x", "tools/tls-59-x"];
    let (code, text) = land(&[&["--dry-run", no_speed][..], &batch].concat(), &[]);
    assert_eq!(code, Some(1), "{text}");
    let target = text.split("--target '").nth(1).expect(&text);
    let target = target.split('\'').next().unwrap();
    let (base, batch_tree) = target
        .strip_prefix("speed ")
        .and_then(|t| t.split_once(".."))
        .expect(target);
    assert_eq!(base, master);
    answer("speed", base, batch_tree);
    let said = format!(
        "owner-yes {} speed {}..{}: al-sem: ",
        &OWNER_YES["--owner-yes=".len()..],
        &base[..8],
        &batch_tree[..8]
    );
    for (push, passed) in [
        (
            None,
            format!("scripts/merge-and-push {OWNER_YES} landing/tls58+tls59"),
        ),
        (Some("--push"), "landed on master".to_owned()),
    ] {
        r.reset_calls();
        std::fs::remove_dir_all(r.root.join("logs")).unwrap();
        let mut args: Vec<&str> = push.into_iter().collect();
        args.extend([no_speed, OWNER_YES]);
        args.extend(batch);
        let (code, text) = land(&args, &[]);
        assert_eq!(code, Some(0), "{text}");
        let pass = text.lines().find(|l| l.starts_with("land: PASS")).unwrap();
        assert!(
            pass.contains(&format!("({said}")) && pass.contains(&passed),
            "{pass}"
        );
        assert!(r.verdict().contains(&format!("\n{said}")), "{text}");
        let calls = r.calls();
        assert_eq!(calls[1], "cdo-gate --no-speed --skip-proven /cdo-ws");
        let pushed = calls.get(2).map(String::as_str);
        let want = format!("merge-and-push {OWNER_YES} landing/tls58+tls59-2");
        assert_eq!(pushed, push.map(|_| want.as_str()), "{calls:?}");
    }
    // The same yes where the speed was measured after all, and failed; not where cdo-speed
    // stopped before it timed anything, or at a call that failed.
    for (says, measured) in [
        (
            "FAIL: prove: CPU time x1.43 (limit 1.2)|FAIL; instructions: build x1.0002",
            true,
        ),
        ("no test result", false),
        (
            "FAIL: call failed: prove; nothing is judged on a failed call",
            false,
        ),
    ] {
        let hook = format!(
            "echo 'cdo-gate: [speed] FAILED, exit 1 (9 s)'; \
             echo 'cdo-gate:   speed                      FAILED (1)                9 s  {says}'"
        );
        let failed = [
            ("STUB_CDO_GATE_RC", "1"),
            ("STUB_CDO_GATE_HOOK", hook.as_str()),
        ];
        let (code, text) = land(&[&[OWNER_YES][..], &batch].concat(), &failed);
        assert_eq!(code, Some(1), "{text}");
        assert!(text.contains("FAIL at cdo"), "{text}");
        assert_eq!(
            text.contains("doesn't cover this measured failure: fix it, or ask anew"),
            measured,
            "{says}: {text}"
        );
    }

    // A machine without an open entry: one yes for an unmeasured profile change, and the CDO
    // phases run with --no-speed by themselves.
    let r = repo();
    r.branch(
        "tools/tls-62-profile",
        &[("Cargo.toml", b"[profile.release-ship]\nopt-level = 1\n")],
    );
    let (base, tree) = (
        r.git(&r.main, &["rev-parse", "master"]),
        r.git(&r.main, &["rev-parse", "tools/tls-62-profile^{tree}"]),
    );
    let question = owner_said_yes("speed,profile", &base, &tree);
    coord_has(&r.root.join("bin"), &question);
    let (code, text) = arm_land(&r, &["--gh-ci", OWNER_YES, "tools/tls-62-profile"]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        r.calls(),
        ["cdo-gate --no-speed --skip-proven /cdo-ws"],
        "{text}"
    );

    // Master moves while land waits for the slot: what was checked no longer stands.
    let r = repo();
    let script = wrapped_land(
        &r,
        &format!(
            "[ \"$1\" != acquire ] || git -C '{}' commit -q --allow-empty -m side",
            r.main.display()
        ),
    );
    let (code, text) = run_out(r.land_cmd(&script, &["tools/tls-58-x"], &[]));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("master moved while land waited for the CDO slot"),
        "{text}"
    );
    assert!(r.landing_branches().is_empty() && r.calls().is_empty());
}

/// ⟨TLS-323, TLS-330⟩ merge-and-push by hand, on either host: a trusted gate record is not
/// enough for product code. Without the proof of its speed nothing moves, nor with it when
/// the branch holds one branch of scripts and one of product code; with it, or with the
/// owner's yes for exactly this merge, it is pushed. origin's master is read again right
/// before anything moves, and the commit the push moved it from is checked after.
#[cfg(target_os = "linux")]
#[test]
fn merge_and_push_needs_the_speed_proof_on_every_host() {
    let r = repo();
    crate::gate_scripts::copy_gate_scripts(&r.main);
    // The real cdo-speed, but for the `--warm` build a push starts in the background.
    let speed = r.main.join("scripts/cdo-speed");
    std::fs::rename(&speed, r.main.join("scripts/cdo-speed.real")).unwrap();
    std::fs::write(
        &speed,
        // (STUB_ASKED: run when cdo-gate asks it whether this host may time.)
        "#!/usr/bin/env python3\nimport os, sys\nif '--warm' not in sys.argv:\n    \
         os.system(os.environ.get('STUB_ASKED', ''))\n    \
         os.execv(sys.executable, [sys.executable, __file__ + '.real', *sys.argv[1:]])\n",
    )
    .unwrap();
    std::fs::set_permissions(&speed, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    std::fs::copy(
        scripts.join("merge-and-push"),
        r.main.join("scripts/merge-and-push"),
    )
    .unwrap();
    let entry = crate::timed_host::entry("open", "q-1");
    std::fs::write(r.main.join("scripts/timed-hosts"), format!("[{entry}]\n")).unwrap();
    git::run(&r.main, &["add", "-A"]);
    git::run(&r.main, &["commit", "-qm", "the real scripts"]);
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    let rev = |what: &str| r.git(&r.main, &["rev-parse", what]);
    let remote = || r.git(&r.root.join("origin.git"), &["rev-parse", "master"]);
    // The branch's gate record for its merge with master, hand-written; the merged tree.
    let gated = |branch: &str| {
        let tree = r.git(&r.main, &["merge-tree", "--write-tree", "master", branch]);
        let of_it = r.git(&r.main, &["commit-tree", &tree, "-m", "x"]);
        let passed = r.main.join(".git/gate-passed");
        std::fs::create_dir_all(&passed).unwrap();
        let grammar = r.git(&r.grammar(), &["rev-parse", "HEAD"]);
        let line = format!(
            "gh-ci 2026-12-13T00:00:00+00:00 run=1 attempt=1 sha={of_it} grammar={grammar}\n"
        );
        std::fs::write(passed.join(&tree), line).unwrap();
        tree
    };
    let push_with = |machine: &str, args: &[&str], env: &[(&str, &str)]| {
        let mut cmd = std::process::Command::new("bash");
        cmd.arg(r.main.join("scripts/merge-and-push"))
            .args(args)
            .current_dir(&r.main);
        clean_env(&mut cmd);
        crate::cdo_slot::owned(&mut cmd)
            .env("TMPDIR", &r.root)
            .env("ALSEM_SPEED_CACHE", r.root.join("cache"))
            .env("KRAKEN_TARGET", "host:test")
            .env("PATH", r.bin_path())
            .envs(env.iter().copied());
        crate::on_host(&mut cmd, machine);
        run_out(cmd)
    };
    let push = |machine: &str, branch: &str| push_with(machine, &[branch], &[]);

    let tree = gated("tools/tls-58-x");
    let before = rev("master");
    let (code, text) = push("aarch64", "tools/tls-58-x");
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("f58.txt is product code, and no proof says"),
        "{text}"
    );
    assert_eq!((rev("master"), remote()), (before.clone(), before.clone()));

    let proofs = r.main.join(".git/speed-passed");
    std::fs::create_dir_all(&proofs).unwrap();
    let blob = rev("master:scripts/timed-hosts");
    let grammar = r.git(&r.grammar(), &["rev-parse", "HEAD"]);
    let grammar = format!("{grammar}/{grammar}"); // ⟨TLS-357⟩ base's/head's
    let prove = |tree: &str| {
        let line = format!(
            "speed-passed base={before} tree={tree} entry={blob} host=host:test grammar={grammar}\n"
        );
        std::fs::write(proofs.join(tree), line).unwrap();
    };
    r.branch("tools/tls-66-y", &[("scripts/y", b"y")]);
    r.branch("tools/tls-67-p", &[("f67.txt", b"67")]);
    let both = "landing/both";
    git::run(&r.main, &["switch", "-qc", both, "tools/tls-66-y"]);
    git::run(&r.main, &["merge", "-q", "--no-edit", "tools/tls-67-p"]);
    git::run(&r.main, &["switch", "-q", "master"]);
    prove(&gated(both));
    let (code, text) = push("aarch64", both);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("the same landing changes scripts/y: land the scripts first"),
        "{text}"
    );
    assert_eq!((rev("master"), remote()), (before.clone(), before.clone()));

    prove(&tree);
    let (code, text) = push("aarch64", "tools/tls-58-x");
    assert_eq!(code, Some(0), "{text}");
    assert_ne!(remote(), before);

    r.branch("tools/tls-65-plain", &[("f65.txt", b"65")]);
    gated("tools/tls-65-plain");
    let before = rev("master");
    let (code, text) = push("x86_64", "tools/tls-65-plain");
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("f65.txt is product code, and no proof says"),
        "{text}"
    );
    assert_eq!((rev("master"), remote()), (before.clone(), before.clone()));
    let x86_proof = |base: &str, tree: &str| {
        let line = format!(
            "speed-passed base={base} tree={tree} entry=x86_64 host=x86_64 grammar={grammar}\n"
        );
        std::fs::write(proofs.join(tree), line).unwrap();
    };
    x86_proof(&before, &gated("tools/tls-65-plain"));
    let (code, text) = push("x86_64", "tools/tls-65-plain");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(remote(), rev("master"));

    // The owner's yes in place of a proof, for this merge only; its line is in the output.
    let yes = crate::timed_host::OWNER_YES;
    for (machine, branch, file) in [
        ("aarch64", "tools/tls-71-a", "f71.txt"),
        ("x86_64", "tools/tls-72-b", "f72.txt"),
    ] {
        r.branch(branch, &[(file, b"x")]);
        let (before, tree) = (rev("master"), gated(branch));
        let question = crate::timed_host::owner_said_yes("speed", &before, &tree);
        crate::timed_host::coord_has(&r.root.join("bin"), &question);
        let (code, text) = push(machine, branch);
        assert_eq!(code, Some(1), "no id given: {text}");
        let (code, text) = push_with(machine, &[yes, branch], &[]);
        assert_eq!(code, Some(0), "{text}");
        let line = format!(
            "merge-and-push: owner-yes {} speed {}..{}: ",
            &yes["--owner-yes=".len()..],
            &before[..8],
            &tree[..8]
        );
        assert!(text.contains(&line), "{line}: {text}");
        assert_eq!(remote(), rev("master"));
    }

    // origin's master moves after it was read and checked: nothing moves here.
    let origin = r.root.join("origin.git");
    r.branch("tools/tls-73-c", &[("f73.txt", b"x")]);
    let before = rev("master");
    let tree = gated("tools/tls-73-c");
    x86_proof(&before, &tree);
    let side = r.git(
        &r.main,
        &["commit-tree", "master^{tree}", "-p", "master", "-m", "side"],
    );
    let moves = format!(
        "git -C '{}' push -q '{}' {side}:refs/heads/master",
        r.main.display(),
        origin.display()
    );
    let (code, text) = push_with("x86_64", &["tools/tls-73-c"], &[("STUB_ASKED", &moves)]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(&format!(
            "origin's master is at {side} now, not at {before} as checked; nothing merged"
        )),
        "{text}"
    );
    assert_eq!((rev("master"), remote()), (before.clone(), side));
    git::run(&r.main, &["push", "-qf", "origin", "master"]);

    // It moves in the last instant, to a commit the merge holds, so the push goes through:
    // a loud failure with both commits, and nothing is taken back.
    let tip = rev("tools/tls-73-c");
    let moves = format!("git push -q '{}' {tip}:refs/heads/master", origin.display());
    let (code, text) = push_with(
        "x86_64",
        &["tools/tls-73-c"],
        &[("MERGE_AND_PUSH_TEST_AFTER_CAS", &moves)],
    );
    assert_eq!(code, Some(1), "{text}");
    for part in [
        "MASTER ALREADY HAS THE CODE".to_owned(),
        format!(
            "moved origin's master from {tip} to {}, and the checks were made against {before}",
            rev("master")
        ),
    ] {
        assert!(text.contains(&part), "{part}: {text}");
    }
    assert_eq!(remote(), rev("master"));
    assert_eq!(rev("master^1"), before);

    // Another push of this very commit came first: not "this push moved it".
    r.branch("tools/tls-74-d", &[("f74.txt", b"x")]);
    x86_proof(&rev("master"), &gated("tools/tls-74-d"));
    let first = format!(
        "git push -q '{}' master:refs/heads/master",
        origin.display()
    );
    let (code, text) = push_with(
        "x86_64",
        &["tools/tls-74-d"],
        &[("MERGE_AND_PUSH_TEST_AFTER_CAS", &first)],
    );
    assert_eq!(code, Some(1), "{text}");
    let already = format!(
        "MASTER ALREADY HAS THE CODE, ON A BASE NOBODY CHECKED: origin's master was already at {}",
        rev("master")
    );
    assert!(text.contains(&already), "{already}: {text}");
}

/// ⟨TLS-228⟩ Only a run for exactly the landing commit counts: a run for
/// another commit is never judged, and with no run for ours the landing stops
/// at the deadline, naming what it saw.
///
/// Proof (2026-12-03): the headSha filter in gh_find dropped (every run kept)
/// -> red (run 8 was judged and passed); restored -> passed. Re-run
/// 2026-12-04 after code r1 (the run name joined the filter; only the sha part
/// dropped): red; restored -> passed.
#[test]
fn land_gh_ci_judges_only_the_landing_commit() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        r#"[{"databaseId":8,"headSha":"0123456789abcdef","displayTitle":"@TITLE@"}]"#,
        &[GH_GREEN],
        &[("LAND_GH_TIMEOUT_S", "3")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no run \"land "), "{text}");
    assert!(text.contains("(seen: 8 for 01234567 \"land "), "{text}");
}

/// ⟨TLS-228, sol code r1⟩ Only this landing's run counts: a run someone else
/// dispatched for the same commit (another grammar, say; ci.yml names it after
/// ITS land_id, or not at all) is neither judged nor cancelled, even when it
/// is listed first.
///
/// Proof (2026-12-04): the run-name filter dropped from gh_find -> red (two
/// runs for the commit stopped the landing); restored -> passed.
#[test]
fn land_gh_ci_ignores_a_run_it_did_not_dispatch() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        r#"[{"databaseId":9,"headSha":"@SHA@","displayTitle":"land someone-else"},{"databaseId":7,"headSha":"@SHA@","displayTitle":"@TITLE@"}]"#,
        &[GH_GREEN],
        &[],
    );
    assert_eq!(code, Some(0), "{text}");
    let gh = r.gh_calls();
    assert!(gh.iter().any(|c| c.starts_with("gh run view 7 ")), "{gh:?}");
    assert!(gh.iter().all(|c| !c.contains(" 9")), "{gh:?}");
}

/// ⟨TLS-228⟩ Two runs of this landing for its commit (a duplicate dispatch):
/// neither is judged, the landing stops, and both are cancelled.
///
/// Proof (2026-12-03): the `n <= 1` check dropped (the first id taken) -> red;
/// restored -> passed.
#[test]
fn land_gh_ci_two_runs_for_one_commit_stop_it() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        r#"[{"databaseId":7,"headSha":"@SHA@","displayTitle":"@TITLE@"},{"databaseId":9,"headSha":"@SHA@","displayTitle":"@TITLE@"}]"#,
        &[GH_GREEN],
        &[],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("2 runs \"land "), "{text}");
    for id in ["7", "9"] {
        assert!(
            r.gh_calls().contains(&format!("gh run cancel {id}")),
            "{:?}",
            r.gh_calls()
        );
    }
}

/// ⟨TLS-428⟩ GitHub starts the run late: until then it is listed under the plain name "CI".
/// After LAND_GH_LOST_S land says so once, with the run it did see and the command to look
/// it up, dispatches nothing more, and lands on the run once it has its name. A run that is
/// late by less than that gets no warning.
///
/// Breaks (run 2026-12-22, red as said): `!gh_late_said` dropped -> the first row red (a warning at
/// every look); `SECONDS - gh_start >= gh_lost_s` dropped -> the second row red; a second
/// `gh workflow run` beside the warning -> the first row red.
#[test]
fn land_gh_ci_warns_once_when_github_starts_the_run_late() {
    const UNNAMED: &str = r#"[{"databaseId":7,"headSha":"@SHA@","displayTitle":"CI"}]"#;
    for (lost_s, warnings) in [("2", 1), ("60", 0)] {
        let r = repo();
        r.gh_answers(UNNAMED, &[GH_GREEN]);
        let mut child = spawn_gh_land(&r, &["tools/tls-58-x"], &[("LAND_GH_LOST_S", lost_s)]);
        if warnings == 1 {
            wait_for_out(&r, "land: WARNING: GitHub shows no run");
        }
        // Three more looks that show no run of ours.
        let looks = || {
            let calls = r.gh_calls();
            calls
                .iter()
                .filter(|c| c.starts_with("gh run list"))
                .count()
        };
        let (seen, t0) = (looks(), std::time::Instant::now());
        while looks() < seen + 3 {
            assert!(t0.elapsed().as_secs() < 60, "land stopped looking");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        std::fs::write(r.gh_dir().join("list"), GH_LIST).unwrap();
        let status = wait_at_most(&mut child, 60);
        let out = std::fs::read_to_string(r.root.join("out")).unwrap();
        assert_eq!(status.code(), Some(0), "{lost_s}: {out}");
        assert_eq!(
            out.matches("land: WARNING: GitHub shows no run").count(),
            warnings,
            "{lost_s}: {out}"
        );
        if warnings == 1 {
            assert!(
                out.contains("(seen: 7 for ")
                    && out.contains("up to about 35 minutes seen")
                    && out.contains(
                        "gh run list --workflow ci.yml --branch landing/tls58 --event workflow_dispatch"
                    ),
                "{out}"
            );
        }
        let calls = r.gh_calls();
        let dispatches = calls.iter().filter(|c| c.starts_with("gh workflow run"));
        assert_eq!(dispatches.count(), 1, "{lost_s}: {calls:?}");
    }
}

/// ⟨TLS-228, Fable P3-2⟩ The deadline gets one more read: a run that went
/// green while land could not look still lands. Here the first read (pending)
/// is before the 3 s deadline (3, not 1: `SECONDS` counts whole seconds) and
/// the next poll is 30 s away, so the next read is the one at the deadline, and
/// it sees green (TLS-230: the agentflow step that used to outlast the
/// deadline is gone).
///
/// Proof (2026-12-03 on the agentflow form, 2026-12-04 on this one, with
/// Edit): the stop at the deadline taken before that read -> red; restored ->
/// passed.
#[test]
fn land_gh_ci_reads_once_more_past_the_deadline() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_PENDING, GH_GREEN],
        &[("LAND_GH_TIMEOUT_S", "3"), ("LAND_GH_POLL_S", "30")],
    );
    assert_eq!(code, Some(0), "{text}");
}

/// ⟨TLS-228, Fable P3⟩ gh failing stops the landing only after it failed on
/// every call for LAND_GH_ERR_S of awake time; one answer resets it.
///
/// Proof (2026-12-03): a stop on the first error -> red (the short spell
/// stopped it); restored -> passed.
#[test]
fn land_gh_ci_survives_a_short_spell_of_gh_errors() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    std::fs::write(r.gh_dir().join("errors"), "3").unwrap();
    let env = r.gh_env(&[]);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut args = vec!["--gh-ci", "tools/tls-58-x"];
    let (code, text) = r.land(&args, &env);
    assert_eq!(code, Some(0), "3 errors in 10 s allowed: {text}");

    r.gh_answers(GH_LIST, &[GH_GREEN]);
    std::fs::write(r.gh_dir().join("errors"), "99").unwrap();
    let env = r.gh_env(&[("LAND_GH_ERR_S", "2")]);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    args[1] = "tools/tls-59-x";
    let (code, text) = r.land(&args, &env);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at gh-ci: gh failed for"), "{text}");
}

/// ⟨TLS-228, sol r2 #3⟩ A failed dispatch can still have made a run (GitHub
/// made it, gh reported an error): the stop looks it up by the landing commit
/// and cancels it. A cdo-gate failure while the run is still pending cancels
/// the run too, or says none was found (TLS-230: was an agentflow failure).
///
/// Proof (2026-12-03 on the agentflow form, 2026-12-04 on this one, with
/// Edit): dispatch_called set only after a successful dispatch -> red (no cancel);
/// gh_cancel's lookup dropped -> red; each restored -> passed.
#[test]
fn land_gh_ci_failed_dispatch_or_cdo_cancels_the_run() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_GREEN],
        &[("STUB_GH_DISPATCH_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at dispatch"), "{text}");
    assert!(
        r.gh_calls().contains(&"gh run cancel 7".to_string()),
        "{:?}",
        r.gh_calls()
    );
    assert!(r.calls().is_empty(), "{:?}", r.calls());

    let (code, text) = r.gh_land(
        &["tools/tls-59-x"],
        GH_LIST,
        &[GH_PENDING],
        &[("STUB_CDO_GATE_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at cdo"), "{text}");
    assert!(text.contains("cancelled GitHub run 7"), "{text}");
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        "[]",
        &[GH_PENDING],
        &[("STUB_CDO_GATE_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no GitHub run found to cancel"), "{text}");
    assert!(r.remote_branches().is_empty(), "{:?}", r.remote_branches());
}

/// ⟨TLS-228⟩ What the GitHub path needs is checked before anything is merged:
/// gh logged in (the refusal names the local path). A landing name origin
/// already has (a failed landing's kept branch) is taken like a local one.
///
/// Proof (2026-12-03): the `gh auth status` check dropped -> red; `taken`
/// asking local refs only -> red (land took the name origin has); each
/// restored -> passed.
#[test]
fn land_gh_ci_checks_gh_and_origin_first() {
    let r = repo();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_GREEN],
        &[("STUB_GH_AUTH_RC", "1")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("gh is not logged in") && text.contains("without --gh-ci"),
        "{text}"
    );
    assert!(r.landing_branches().is_empty());

    git::run(
        &r.main,
        &["push", "-q", "origin", "master:refs/heads/landing/tls58"],
    );
    let (code, text) = r.gh_land(&["tools/tls-58-x"], GH_LIST, &[GH_GREEN], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("landing branch: landing/tls58-2"), "{text}");
    // A pass without --push keeps the branch it pushed.
    assert_eq!(r.remote_branches(), ["landing/tls58", "landing/tls58-2"]);
}

/// ⟨TLS-228⟩ The slot: free while land pushes and dispatches (a lane's CDO
/// run is not held up by GitHub), held when cdo-gate runs. TLS-230: read at
/// the dispatch (was: in the agentflow step).
///
/// Proof (2026-12-03; again 2026-12-04 on the TLS-230 form, with Edit): the
/// GitHub path taking the slot at the check -> red; restored -> passed.
#[test]
fn land_gh_ci_takes_the_slot_only_for_cdo() {
    let r = repo();
    let status = format!(
        "CDO_SLOT_DIR='{}' bash '{}/scripts/cdo-slot' status >> \"$STUB_LOG\" 2>&1",
        r.root.join("slot").display(),
        env!("CARGO_MANIFEST_DIR")
    );
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_PENDING, GH_GREEN],
        &[
            ("STUB_GH_DISPATCH_HOOK", &status),
            ("STUB_CDO_GATE_HOOK", &status),
        ],
    );
    assert_eq!(code, Some(0), "{text}");
    let calls = r.calls();
    assert_eq!(calls[0], "free", "{calls:?}");
    assert_eq!(calls[1], "cdo-gate --skip-proven /cdo-ws");
    assert!(calls[2].starts_with("held by land"), "{calls:?}");
}

/// Waits (at most 60 s) until a background land's output (`<root>/out`) holds `what`.
fn wait_for_out(r: &Repo, what: &str) -> String {
    let t0 = std::time::Instant::now();
    loop {
        let out = std::fs::read_to_string(r.root.join("out")).unwrap_or_default();
        if out.contains(what) {
            return out;
        }
        assert!(
            t0.elapsed().as_secs() < 60,
            "no {what:?} in land's output: {out}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Gone, or a zombie nobody reaped yet.
fn gone(pid: i32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.is_empty() || stat.split(") ").nth(1).is_some_and(|s| s.starts_with('Z'))
}

/// ⟨TLS-267⟩ A GitHub run that outlasts cdo-gate: once cdo-gate passed, land
/// lets the CDO slot go (logged, and in the verdict) and waits for GitHub
/// without it: the slot reads free, another owner's acquire succeeds, and the
/// landing still completes once the run is green. A process cdo-gate left
/// behind has ended before the release (the slot outlives all of cdo-gate).
///
/// Proof (2026-12-08, with Edit): the release skipped (`if false && ...`) -> red
/// (no release line); the leftover stop skipped -> red (the leftover outlived
/// the release); each restored -> passed.
#[test]
fn land_gh_ci_lets_the_slot_go_once_cdo_passed() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let pidfile = r.root.join("leftover.pid");
    let hook = format!(
        "sleep 300 >/dev/null 2>&1 & echo $! > '{}'",
        pidfile.display()
    );
    let mut child = spawn_gh_land(
        &r,
        &["--push", "tools/tls-58-x"],
        &[("STUB_CDO_GATE_HOOK", &hook)],
    );
    let out = wait_for_out(&r, "land: released the CDO slot at ");
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(gone(pid), "cdo-gate's leftover outlived the release: {out}");
    let (code, text) = r.slot("other", &["status"]);
    assert_eq!((code, text.trim()), (Some(0), "free"), "{out}");
    let (code, text) = r.slot("other", &["acquire", "lane", "after the land's cdo"]);
    assert_eq!(code, Some(0), "another owner takes the slot: {text}");
    let (code, text) = r.slot("other", &["release"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "GitHub was still running: {:?}",
        r.calls()
    );
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(
        out.contains("land: PASS: landing/tls58 landed on master"),
        "{out}"
    );
    assert!(
        r.calls()
            .contains(&"merge-and-push landing/tls58".to_string())
    );
    assert!(r.verdict().contains("\nslot released "), "{}", r.verdict());
}

/// ⟨TLS-267⟩ After the release another owner may hold the slot TIMED while
/// GitHub runs: merge-and-push (which builds) waits for that timing to end,
/// and land never takes the slot again.
///
/// Proof (2026-12-08, with Edit): the wait skipped (`if false && ...`) -> red
/// (no wait; land went on to merge-and-push); restored -> passed.
#[test]
fn land_gh_ci_push_waits_for_a_timing() {
    struct Owned(std::process::Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(&r, &["--push", "tools/tls-58-x"], &[]);
    wait_for_out(&r, "land: released the CDO slot at ");
    let mut cmd = std::process::Command::new("sleep");
    cmd.arg("600");
    let timer = Owned(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let tpid = timer.0.id().to_string();
    let (code, text) = r.slot(
        "other",
        &["acquire", "lane", "a timing", "--bind", &tpid, "--timed"],
    );
    assert_eq!(code, Some(0), "{text}");
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    let out = wait_for_out(&r, "merge-and-push waits for the timing to end");
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "merge-and-push ran under another owner's timing: {out}"
    );
    let (code, text) = r.slot("other", &["probe"]);
    assert!(
        code == Some(0) && text.contains("held by lane (a timing)") && text.contains("timed=1"),
        "land took nothing back: {text}"
    );
    // The hold and its timing end with the process they are bound to (TLS-370:
    // release would refuse while the timing runs).
    drop(timer);
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(out.contains("land: the timing ended after "), "{out}");
    assert!(
        r.calls()
            .contains(&"merge-and-push landing/tls58".to_string())
    );
}

/// ⟨TLS-267⟩ The local path is unchanged: land holds the slot through
/// merge-and-push.
///
/// Proof (2026-12-08, with Edit): a `cdo-slot release` before the push step ->
/// red (merge-and-push saw `free`); removed -> passed.
#[test]
fn land_local_holds_the_slot_through_the_push() {
    let r = repo();
    let status = format!(
        "CLAUDE_CODE_SESSION_ID=other CDO_SLOT_TOKEN= CDO_SLOT_DIR='{}' bash '{}/scripts/cdo-slot' status >> \"$STUB_LOG\" 2>&1",
        r.root.join("slot").display(),
        env!("CARGO_MANIFEST_DIR")
    );
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[("STUB_MERGE_AND_PUSH_HOOK", &status)],
    );
    assert_eq!(code, Some(0), "{text}");
    let calls = r.calls();
    let push = calls
        .iter()
        .position(|c| c == "merge-and-push landing/tls58")
        .unwrap();
    assert!(calls[push + 1].starts_with("held by land"), "{calls:?}");
    assert!(!r.verdict().contains("slot released"), "{}", r.verdict());
}

/// ⟨TLS-461⟩ A TERM to land while merge-and-push runs (the stub sits in it until the test
/// lets it go) is only noted, on the local and the GitHub path: land lives until the push
/// has ended (the local path keeps the CDO slot too), writes the push's verdict, says
/// whether master has the landing, and exits 143. The stub pushes for real in the first two
/// rows; in the third it fails and nothing moves, in the fourth it pushes and then fails
/// (origin took the push, the answer was lost).
///
/// Breaks (run 2026-12-22, red as said): the `# push` section's three traps removed -> the local
/// rows red (land died of the TERM while the push ran); those traps with `exit 143` in
/// place of `sig=143` -> every row red (no push verdict); `has_landing`'s `1)` arm printing
/// the `0)` text -> the third row red.
#[test]
fn land_term_during_the_push_is_noted_until_it_ends() {
    for (gh_ci, pushes, push_rc) in [
        (false, true, "0"),
        (true, true, "0"),
        (false, false, "1"),
        (true, true, "1"),
    ] {
        let row = format!("gh_ci={gh_ci} pushes={pushes} rc={push_rc}");
        let r = repo();
        let go = r.root.join("go");
        let push = if pushes {
            "git merge -q --ff-only \"$1\" && git push -q origin master; "
        } else {
            ""
        };
        // At most 60 s, so a failing test leaves no stub behind.
        let hook = format!(
            "n=0; while [ ! -e '{}' ] && [ $n -lt 600 ]; do sleep 0.1; n=$((n+1)); done; \
             {push}echo push-ended >> \"$STUB_LOG\"",
            go.display()
        );
        let env = [
            ("STUB_MERGE_AND_PUSH_HOOK", hook.as_str()),
            ("STUB_MERGE_AND_PUSH_RC", push_rc),
        ];
        let args = ["--push", "tools/tls-58-x"];
        let mut child = if gh_ci {
            r.gh_answers(GH_LIST, &[GH_GREEN]);
            spawn_gh_land(&r, &args, &env)
        } else {
            let out = std::fs::File::create(r.root.join("out")).unwrap();
            r.land_cmd(&r.scripts().join("land"), &args, &env)
                .stdout(out.try_clone().unwrap())
                .stderr(out)
                .spawn()
                .unwrap()
        };
        wait_for_call(&r, "merge-and-push landing/tls58");
        // SAFETY: TERM to the land process this test started, and to it alone.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        std::thread::sleep(std::time::Duration::from_secs(2));
        let early = child.try_wait().unwrap();
        let slot = r.slot("other", &["status"]).1;
        std::fs::write(&go, "").unwrap();
        assert!(early.is_none(), "{row}: land ended before its push did");
        assert!(
            gh_ci || slot.starts_with("held by land"),
            "{row}: the slot was let go under the push: {slot}"
        );
        let status = wait_at_most(&mut child, 60);
        let out = std::fs::read_to_string(r.root.join("out")).unwrap();
        assert_eq!(status.code(), Some(143), "{row}: {out}");
        assert_eq!(
            r.calls().last().map(String::as_str),
            Some("push-ended"),
            "{row}: {out}"
        );
        let verdict = r.verdict();
        assert!(
            verdict.contains(&format!("\npush {push_rc} ")),
            "{row}: {verdict}"
        );
        assert!(!out.contains("land: PASS"), "{row}: {out}");
        if push_rc == "0" {
            assert!(
                verdict.contains("\npush done, then stopped:land got TERM\n")
                    && out.contains(
                        "land: STOPPED (land got TERM) after the push: landing/tls58 LANDED on master"
                    ),
                "{row}: {verdict}{out}"
            );
        } else {
            let has = if pushes { "has" } else { "does not have" };
            let says = format!("origin's master {has} the landing, local master {has} the landing");
            assert!(
                out.contains("land: FAIL at push (land got TERM): see ")
                    && out.contains(&says)
                    && verdict.contains(&says),
                "{row}: {verdict}{out}"
            );
        }
        let (_, free) = r.slot("other", &["status"]);
        assert!(free.contains("free"), "{row}: {free}");
    }
}

/// ⟨TLS-461⟩ A local `land --push` in a process group of its own, `bin` first on PATH,
/// stderr to `<root>/out` and stdout there too, or to a pipe.
fn spawn_push_land(r: &Repo, piped: bool, env: &[(&str, &str)]) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let path = r.bin_path();
    let mut all = vec![("PATH", path.as_str())];
    all.extend_from_slice(env);
    let out = std::fs::File::create(r.root.join("out")).unwrap();
    let mut cmd = r.land_cmd(
        &r.scripts().join("land"),
        &["--push", "tools/tls-58-x"],
        &all,
    );
    if piped {
        cmd.stdout(std::process::Stdio::piped());
    } else {
        cmd.stdout(out.try_clone().unwrap());
    }
    cmd.stderr(out).process_group(0).spawn().unwrap()
}

/// ⟨TLS-461⟩ A `jq` that says when land marks the push's `event` (start or end), in
/// `<root>/in-mark`, and sits there until `<root>/go` exists (at most 60 s).
fn slow_push_mark(r: &Repo, event: &str) {
    stand_in(
        r,
        "jq",
        &format!(
            "case \" $* \" in *' phase push --arg event {event} '*)\n\
             touch '{0}/in-mark'; n=0\n\
             while [ ! -e '{0}/go' ] && [ $n -lt 600 ]; do sleep 0.1; n=$((n+1)); done ;; esac",
            r.root.display()
        ),
    );
}

/// `<root>/bin/<name>`: runs `body` (shell), then the real `name` with the same arguments.
fn stand_in(r: &Repo, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no {name} on PATH"));
    let file = r.root.join("bin").join(name);
    std::fs::write(
        &file,
        format!("#!/bin/sh\n{body}\nexec '{}' \"$@\"\n", real.display()),
    )
    .unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn wait_for_mark(r: &Repo) {
    let t0 = std::time::Instant::now();
    while !r.root.join("in-mark").exists() {
        assert!(t0.elapsed().as_secs() < 60, "land never marked its push");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// ⟨TLS-461⟩ A signal noted after the traps are set but before the push starts stops it:
/// merge-and-push is never called, and land says so.
///
/// Break (run 2026-12-22, red as said): the `[[ -z "$sig" ]] || ...` line in the push's subshell
/// dropped -> red (merge-and-push runs).
#[test]
fn land_a_signal_before_the_push_starts_stops_it() {
    let r = repo();
    slow_push_mark(&r, "start");
    let mut child = spawn_push_land(&r, false, &[]);
    wait_for_mark(&r);
    // SAFETY: TERM to the land process this test started, and to it alone.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    std::fs::write(r.root.join("go"), "").unwrap();
    let status = wait_at_most(&mut child, 60);
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    let calls = r.calls();
    assert!(
        !calls.iter().any(|c| c.starts_with("merge-and-push")),
        "{calls:?}"
    );
    assert!(
        out.contains("merge-and-push: not started: land got TERM first")
            && out.contains("origin's master does not have the landing")
            && !out.contains("can still arrive")
            && r.verdict().contains("\npush 1 "),
        "{out}{}",
        r.verdict()
    );
}

/// ⟨TLS-461⟩ TERM to land's whole process group, as its header says to end a push that hangs:
///   - `done`: the push had just ended with 0 and the signal kills the `jq` of land's own
///     bookkeeping: the push's line and "LANDED" are still written;
///   - `late`: the push is cut off, and origin moves only after land's first look (the
///     stand-in for a server that finishes a push whose client is gone): land looks again
///     and says origin has it;
///   - `gone`: cut off, and nothing arrives: land says it can still arrive.
///
/// `broken` is `late` with no signal: git's push itself failed (the connection broke), exit 1.
///
/// Breaks (run 2026-12-22, red as said): the push section's `set +e` dropped -> `done` red (no push
/// line); its second look dropped -> `late` red; its `sleep 10` dropped -> `late` red; the
/// `cut_off=` text dropped -> `gone` red; the `grep` for git's failed push dropped -> `broken` red.
#[test]
fn land_says_where_master_is_after_a_push_that_was_cut_off() {
    for case in ["done", "late", "gone", "broken"] {
        let r = repo();
        // land's own pause between its two looks is the moment the landing arrives.
        stand_in(
            &r,
            "sleep",
            &format!(
                "if [ \"$*\" = 10 ] && grep -qsE '^push (143|1) ' '{}'/logs/*/verdict; then\n\
                 {}; exit 0\nfi",
                r.root.display(),
                if case == "gone" {
                    ":".to_string()
                } else {
                    format!(
                        "git -C '{}' push -q origin landing/tls58:master",
                        r.main.display()
                    )
                }
            ),
        );
        let hook = match case {
            "done" => {
                slow_push_mark(&r, "end");
                String::new()
            }
            "broken" => format!(
                "echo 'merge-and-push: git push origin master failed; x'; touch '{}/in-mark'",
                r.root.display()
            ),
            _ => format!("touch '{}/in-mark'; sleep 60", r.root.display()),
        };
        let push_rc = if case == "broken" { "1" } else { "0" };
        let mut child = spawn_push_land(
            &r,
            false,
            &[
                ("STUB_MERGE_AND_PUSH_HOOK", &hook),
                ("STUB_MERGE_AND_PUSH_RC", push_rc),
            ],
        );
        wait_for_mark(&r);
        if case != "broken" {
            // SAFETY: TERM to the process group this test made for land.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM) };
        }
        let status = wait_at_most(&mut child, 60);
        let out = std::fs::read_to_string(r.root.join("out")).unwrap();
        let verdict = r.verdict();
        let (code, line, says) = match case {
            "done" => (143, "\npush 0 ", "landing/tls58 LANDED on master"),
            "late" => (143, "\npush 143 ", "origin's master has the landing"),
            "broken" => (1, "\npush 1 ", "origin's master has the landing"),
            _ => (
                143,
                "\npush 143 ",
                "origin's master does not have the landing",
            ),
        };
        assert_eq!(status.code(), Some(code), "{case}: {out}");
        assert!(
            verdict.contains(line) && out.contains(says),
            "{case}: {verdict}{out}"
        );
        assert_eq!(
            out.contains("a push that was cut off can still arrive"),
            case == "gone",
            "{case}: {out}"
        );
        assert_eq!(
            verdict.contains("\npush done, then stopped:land got TERM\n"),
            case == "done",
            "{case}: {verdict}"
        );
        assert!(r.slot("other", &["status"]).1.contains("free"), "{case}");
    }
}

/// ⟨TLS-461⟩ The terminal closed during the push (its reader is gone, then HUP): land still
/// writes that the landing is on master, and exits 129, not 1.
///
/// Breaks (run 2026-12-22, red as said): `trap : PIPE` dropped -> red (land dies of SIGPIPE); the
/// push section's `set +e` dropped -> red (the failed `echo` ends land with 1).
#[test]
fn land_with_its_terminal_closed_still_records_the_push() {
    let r = repo();
    let go = r.root.join("go");
    let hook = format!(
        "n=0; while [ ! -e '{}' ] && [ $n -lt 600 ]; do sleep 0.1; n=$((n+1)); done",
        go.display()
    );
    let mut child = spawn_push_land(&r, true, &[("STUB_MERGE_AND_PUSH_HOOK", &hook)]);
    wait_for_call(&r, "merge-and-push landing/tls58");
    drop(child.stdout.take());
    // SAFETY: HUP to the land process this test started, and to it alone.
    unsafe { libc::kill(child.id() as i32, libc::SIGHUP) };
    std::fs::write(&go, "").unwrap();
    let status = wait_at_most(&mut child, 60);
    let verdict = r.verdict();
    assert_eq!(status.code(), Some(129), "{verdict}");
    assert!(
        verdict.contains("\npush 0 ")
            && verdict.contains("\npush done, then stopped:land got HUP\n"),
        "{verdict}"
    );
}

/// ⟨TLS-461⟩ A failed push and an origin that can't be read: land says it does not know
/// where origin's master is, never "does not have".
///
/// Break (run 2026-12-22, red as said): `has_landing`'s `*)` arm printing the `1)` text -> red.
#[test]
fn land_says_not_known_when_origin_cannot_be_read() {
    let r = repo();
    let (code, text) = r.land(
        &["--push", "tools/tls-58-x"],
        &[
            (
                "STUB_MERGE_AND_PUSH_HOOK",
                "git remote set-url origin /nowhere/origin.git",
            ),
            ("STUB_MERGE_AND_PUSH_RC", "1"),
        ],
    );
    assert_eq!(code, Some(1), "{text}");
    let says = "origin's master NOT KNOWN to have the landing or not (it can't be read), \
                local master does not have the landing";
    assert!(
        text.contains(says) && r.verdict().contains(says),
        "{text}{}",
        r.verdict()
    );
}

/// ⟨TLS-267⟩ A land whose `cdo-slot` is a wrapper: `<root>/wbin` links every
/// real script but cdo-slot, which runs `body` (shell; `$real` is the real
/// cdo-slot, `$W` the folder) and then the real one. Returns `wbin/land`.
/// A file the test wrote into `wbin` first (a stand-in) is kept.
fn wrapped_land(r: &Repo, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let w = r.root.join("wbin");
    std::fs::create_dir_all(&w).unwrap();
    let real = r.scripts();
    for e in std::fs::read_dir(&real).unwrap() {
        let e = e.unwrap();
        if e.file_name() != "cdo-slot" && !w.join(e.file_name()).exists() {
            std::os::unix::fs::symlink(e.path(), w.join(e.file_name())).unwrap();
        }
    }
    let slot = w.join("cdo-slot");
    // ⟨TLS-349⟩ land reads cdo-slot's SLOT_FILES from the cdo-slot beside it: the
    // wrapper carries the real one's list.
    let set: String = crate::cdo_slot::slot_files()
        .iter()
        .map(|f| format!("    scripts/{f}\n"))
        .collect();
    std::fs::write(
        &slot,
        format!(
            "#!/bin/bash\nSLOT_FILES=(\n{set})\nreal='{}'\nW='{}'\n{body}\nexec bash \"$real\" \"$@\"\n",
            real.join("cdo-slot").display(),
            w.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&slot, std::fs::Permissions::from_mode(0o755)).unwrap();
    w.join("land")
}

/// [`spawn_gh_land`] with the land script `land`.
fn spawn_gh_land_at(
    r: &Repo,
    land: &Path,
    args: &[&str],
    extra: &[(&str, &str)],
) -> std::process::Child {
    let env = r.gh_env(extra);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut all = vec!["--gh-ci"];
    all.extend_from_slice(args);
    let out = std::fs::File::create(r.root.join("out")).unwrap();
    r.land_cmd(land, &all, &env)
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap()
}

/// ⟨TLS-267, Fable r1 P3-1⟩ A `cdo-slot probe` that keeps failing is no "not
/// timed": the timing-wait retries, then stops the landing after
/// LAND_GH_ERR_S; merge-and-push never runs (never a blind push).
///
/// Proof (2026-12-08, with Edit): a `break` on a failed probe (the r0 reading:
/// no timing) -> red (exit 0, pushed); removed -> passed.
#[test]
fn land_gh_ci_a_failing_probe_stops_the_push() {
    let r = repo();
    let land = wrapped_land(
        &r,
        "[ \"$1\" = probe ] && { echo 'stub: probe broken' >&2; exit 1; }",
    );
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    let mut child = spawn_gh_land_at(
        &r,
        &land,
        &["--push", "tools/tls-58-x"],
        &[("LAND_GH_ERR_S", "3")],
    );
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(1), "{out}");
    assert!(
        out.contains("FAIL at push: cdo-slot probe failed for ")
            && out.contains("stub: probe broken"),
        "{out}"
    );
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "{:?}",
        r.calls()
    );
    assert!(r.verdict().contains("\ntiming-wait 1 "), "{}", r.verdict());
    assert!(r.remote_branches().is_empty(), "{out}");
}

/// ⟨TLS-267, Fable r2 N3⟩ A short spell of failing probes is survived: the
/// timing-wait retries, and the landing passes once the probe answers.
///
/// Proof (2026-12-08, with Edit): the error-time check as `if true` (stop at
/// the first failure) -> red (FAIL at push); restored -> passed.
#[test]
fn land_gh_ci_survives_a_short_spell_of_probe_errors() {
    let r = repo();
    let land = wrapped_land(
        &r,
        "if [ \"$1\" = probe ]; then n=$(cat \"$W/fails\" 2>/dev/null || echo 0)\n\
         if [ \"$n\" -lt 2 ]; then echo $((n + 1)) > \"$W/fails\"\n\
         echo 'stub: probe broken' >&2; exit 1; fi; fi",
    );
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    let mut child = spawn_gh_land_at(&r, &land, &["--push", "tools/tls-58-x"], &[]);
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert_eq!(
        std::fs::read_to_string(r.root.join("wbin/fails"))
            .unwrap()
            .trim(),
        "2",
        "{out}"
    );
    assert!(
        r.calls()
            .contains(&"merge-and-push landing/tls58".to_string())
    );
}

/// ⟨TLS-267, Fable r2 N1⟩ Only the probe's machine line decides: an untimed
/// hold whose reason reads "timed=1" is no timing, and land does not wait.
///
/// Proof (2026-12-08, with Edit): the r1 match (`grep -q 'timed=1'` over the
/// whole probe text) -> red (land waited, then stopped at its 4 s timeout);
/// restored -> passed.
#[test]
fn land_gh_ci_a_reason_text_is_no_timing() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(
        &r,
        &["--push", "tools/tls-58-x"],
        &[("LAND_SLOT_TIMEOUT_S", "4")],
    );
    wait_for_out(&r, "land: released the CDO slot at ");
    let (code, text) = r.slot("other", &["acquire", "lane", "why probe says timed=1"]);
    assert_eq!(code, Some(0), "{text}");
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(!out.contains("merge-and-push waits"), "{out}");
    let (code, text) = r.slot("other", &["release"]);
    assert_eq!(code, Some(0), "{text}");
}

/// ⟨TLS-267, Fable r1 P3-3/P3-4⟩ A timing that outlasts LAND_SLOT_TIMEOUT_S
/// stops the landing at push, with a verdict line; merge-and-push never runs.
///
/// Proof (2026-12-08, with Edit): a `break` in place of the timeout's stop ->
/// red (exit 0, pushed); removed -> passed.
#[test]
fn land_gh_ci_timing_wait_stops_at_its_timeout() {
    struct Owned(std::process::Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(
        &r,
        &["--push", "tools/tls-58-x"],
        &[("LAND_SLOT_TIMEOUT_S", "3")],
    );
    wait_for_out(&r, "land: released the CDO slot at ");
    let mut cmd = std::process::Command::new("sleep");
    cmd.arg("600");
    let timer = Owned(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let tpid = timer.0.id().to_string();
    let (code, text) = r.slot(
        "other",
        &["acquire", "lane", "a timing", "--bind", &tpid, "--timed"],
    );
    assert_eq!(code, Some(0), "{text}");
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(1), "{out}");
    assert!(
        out.contains("FAIL at push: the CDO slot stayed timed for 3 s"),
        "{out}"
    );
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "{:?}",
        r.calls()
    );
    let v = r.verdict();
    assert!(
        v.contains("\ntiming-wait 1 ") && v.contains("\nfail push: "),
        "{v}"
    );
    // ⟨TLS-370⟩ The hold and its timing end with the process they are bound to;
    // release would refuse while the timing runs.
    drop(timer);
}

/// ⟨TLS-267, Fable r1 P3-2/P3-4⟩ A release that reports failure (here: the
/// keeper ended after all) is logged, and the landing goes on. Another hold
/// taken meanwhile from land's own Claude session survives land's end: the
/// cleanup's release goes by land's token only. With land still counting the
/// slot as its own (`slot_taken` 1), a timing on that hold is still waited for
/// before merge-and-push (Fable r2 N3).
///
/// Proof (2026-12-08, with Edit): the cleanup's `slot_tok release` as a plain
/// `bash "$slot" release` (session included) -> red (the hold was ended:
/// `free`); restored -> passed. `&& ((!slot_taken))` added back to the
/// timing-wait's condition -> red (no wait); removed -> passed.
#[test]
fn land_gh_ci_failed_release_never_ends_a_session_hold() {
    struct Owned(std::process::Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let r = repo();
    let land = wrapped_land(
        &r,
        "if [ \"$1\" = release ] && [ ! -e \"$W/failed-once\" ]; then\n\
         touch \"$W/failed-once\"; bash \"$real\" release >/dev/null 2>&1\n\
         echo 'stub: release reported failure' >&2; exit 1; fi",
    );
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land_at(&r, &land, &["--push", "tools/tls-58-x"], &[]);
    let out = wait_for_out(&r, "land: could not release the CDO slot");
    // land's own Claude session (land_cmd's CLAUDE_CODE_SESSION_ID), no token.
    let (code, text) = r.slot("land-test", &["acquire", "lane", "same session"]);
    assert_eq!(code, Some(0), "the slot is free after all: {text}\n{out}");
    // That hold timed (shared, exit 4), the timing bound to a sleeper.
    let mut cmd = std::process::Command::new("sleep");
    cmd.arg("600");
    let timer = Owned(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let tpid = timer.0.id().to_string();
    let (code, text) = r.slot(
        "land-test",
        &["acquire", "lane", "a timing", "--bind", &tpid, "--timed"],
    );
    assert_eq!(code, Some(4), "{text}");
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    let out = wait_for_out(&r, "merge-and-push waits for the timing to end");
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "merge-and-push ran under the timing: {out}"
    );
    drop(timer);
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(
        r.verdict().contains("\nslot release-failed "),
        "{}",
        r.verdict()
    );
    let (_, text) = r.slot("other", &["status"]);
    assert!(
        text.starts_with("held by lane (same session)"),
        "land's cleanup ended its session's other hold: {text}"
    );
    let (code, text) = r.slot("land-test", &["release"]);
    assert_eq!(code, Some(0), "{text}");
}

/// A process killed (and reaped) when dropped.
struct Owned(std::process::Child);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Another owner's TIMED hold, bound to a sleeper that ends when dropped.
fn other_timed_hold(r: &Repo) -> Owned {
    let mut cmd = std::process::Command::new("sleep");
    cmd.arg("600");
    let timer = Owned(crate::cdo_slot::owned(&mut cmd).spawn().unwrap());
    let tpid = timer.0.id().to_string();
    let (code, text) = r.slot(
        "other",
        &["acquire", "lane", "a timing", "--bind", &tpid, "--timed"],
    );
    assert_eq!(code, Some(0), "{text}");
    timer
}

/// Waits at most `secs` for `child` (KILLed and a panic after that).
fn wait_at_most(child: &mut std::process::Child, secs: u64) -> std::process::ExitStatus {
    let t0 = std::time::Instant::now();
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        if t0.elapsed().as_secs() >= secs {
            let _ = child.kill();
            let _ = child.wait();
            panic!("land still ran after {secs} s");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// ⟨TLS-267, sol r1⟩ The recheck is the last step before the push, after the
/// timing-wait: master moving while land waits out another owner's timing
/// stops the landing; merge-and-push never runs.
///
/// Proof (2026-12-09, with Edit): `recheck "the gates"` back above the
/// timing-wait -> red; restored -> passed (proofs.md).
#[test]
fn land_gh_ci_rechecks_after_the_timing_wait() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(&r, &["--push", "tools/tls-58-x"], &[]);
    wait_for_out(&r, "land: released the CDO slot at ");
    let timer = other_timed_hold(&r);
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    wait_for_out(&r, "merge-and-push waits for the timing to end");
    // A side merge while land waits.
    git::run(&r.main, &["commit", "-q", "--allow-empty", "-m", "side"]);
    // ⟨TLS-370⟩ The hold and its timing end with the process they are bound to;
    // release would refuse while the timing runs.
    drop(timer);
    let status = wait_at_most(&mut child, 60);
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(1), "{out}");
    assert!(
        out.contains("FAIL after the gates: master moved during the gates"),
        "{out}"
    );
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "{:?}",
        r.calls()
    );
    assert!(r.remote_branches().is_empty(), "{out}");
}

/// The PIDs of the hold keepers (`cdo-slot _keep hold`) of `r`'s own slot
/// (as cdo_slot.rs's `keepers`: the keeper itself, not its `$(...)` forks).
fn slot_keepers(r: &Repo) -> Vec<i32> {
    let want = format!("CDO_SLOT_DIR={}", r.root.join("slot").display());
    let is_keeper = |p: i32| {
        let cmd = std::fs::read(format!("/proc/{p}/cmdline")).unwrap_or_default();
        let env = std::fs::read(format!("/proc/{p}/environ")).unwrap_or_default();
        cmd.ends_with(b"_keep\0hold\0") && env.split(|b| *b == 0).any(|v| v == want.as_bytes())
    };
    let parent = |p: i32| -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?;
        stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
    };
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse::<i32>().ok())
        .filter(|&p| is_keeper(p) && !parent(p).is_some_and(is_keeper))
        .collect()
}

/// ⟨TLS-267, sol r2⟩ A STOPPED keeper (it cannot see land end) is still
/// ended by land's release: the release is not cut short (no LAND_GH_CALL_S
/// bound), so cdo-slot's escalation reaches its KILL: the slot is free right
/// after the release, while GitHub still runs, and at land's end.
/// LAND_GH_CALL_S is 4 s here, below that escalation's 5 s.
///
/// Proof (2026-12-09, with Edit): `timeout -k 5 "$call_s"` back on the
/// release (`slot_tok`) -> red; removed -> passed (proofs.md).
#[test]
fn land_gh_ci_release_ends_a_stopped_keeper() {
    let r = repo();
    let go = r.root.join("go");
    let hook = format!(
        "timeout 120 sh -c 'while [ ! -e \"$0\" ]; do sleep 0.1; done' '{}'",
        go.display()
    );
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(
        &r,
        &["--push", "tools/tls-58-x"],
        &[("STUB_CDO_GATE_HOOK", &hook), ("LAND_GH_CALL_S", "4")],
    );
    wait_for_call(&r, "cdo-gate --skip-proven /cdo-ws");
    let k = slot_keepers(&r);
    assert_eq!(k.len(), 1, "precondition: land's one hold keeper: {k:?}");
    // SAFETY: SIGSTOP to the keeper of this test's own slot.
    unsafe { libc::kill(k[0], libc::SIGSTOP) };
    std::fs::write(&go, "").unwrap();
    // The release's outcome, with GitHub still running (land still alive).
    let t0 = std::time::Instant::now();
    let out = loop {
        let out = std::fs::read_to_string(r.root.join("out")).unwrap_or_default();
        if out.contains("land: released the CDO slot at ")
            || out.contains("land: could not release the CDO slot")
        {
            break out;
        }
        assert!(t0.elapsed().as_secs() < 60, "no release in 60 s: {out}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let (_, held) = r.slot("other", &["status"]);
    let alive = !gone(k[0]);
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    let status = wait_at_most(&mut child, 90);
    let end = std::fs::read_to_string(r.root.join("out")).unwrap();
    if !gone(k[0]) {
        // SAFETY: as above; a red case can leave it stopped.
        unsafe { libc::kill(k[0], libc::SIGKILL) };
    }
    assert_eq!(
        held.trim(),
        "free",
        "the slot was still held after the release: {out}"
    );
    assert!(!alive, "the stopped keeper outlived the release: {out}");
    assert!(out.contains("land: released the CDO slot at "), "{out}");
    assert_eq!(status.code(), Some(0), "{end}");
    let (_, text) = r.slot("other", &["status"]);
    assert_eq!(text.trim(), "free", "{end}");
}

/// ⟨TLS-267, sol r2⟩ A cleanup release that fails is said, on land's output
/// and in the verdict, with cdo-slot's holder line.
#[test]
fn land_gh_ci_says_an_unconfirmed_cleanup_release() {
    let r = repo();
    let land = wrapped_land(
        &r,
        "[ \"$1\" = release ] && { echo 'stub: release refused' >&2; exit 1; }",
    );
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    let mut child = spawn_gh_land_at(&r, &land, &["--push", "tools/tls-58-x"], &[]);
    let status = wait_at_most(&mut child, 90);
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(
        out.contains("land: could not release the CDO slot at the end")
            && out.contains("it may still be held: held by land"),
        "{out}"
    );
    let v = r.verdict();
    assert!(
        v.contains("\nslot cleanup-release-failed ")
            && v.contains("it may still be held: held by land"),
        "{v}"
    );
}

/// ⟨TLS-267, sol r1⟩ A probe that hangs is bounded (LAND_GH_CALL_S) and
/// counts as a failed probe: after LAND_GH_ERR_S of them the landing stops,
/// never a blind push.
///
/// Proof (2026-12-09, with Edit): the probe's `timeout -k 5 "$call_s"`
/// dropped -> red; restored -> passed (proofs.md).
#[test]
fn land_gh_ci_a_hung_probe_stops_the_push() {
    let r = repo();
    let land = wrapped_land(&r, "[ \"$1\" = probe ] && exec sleep 120");
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    let mut child = spawn_gh_land_at(
        &r,
        &land,
        &["--push", "tools/tls-58-x"],
        &[("LAND_GH_CALL_S", "30"), ("LAND_GH_ERR_S", "3")],
    );
    // Two probes of 30 s each (the first starts the error time); the stub
    // hangs 120 s, so an unbounded probe passes this limit.
    let status = wait_at_most(&mut child, 110);
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(1), "{out}");
    assert!(
        out.contains("FAIL at push: cdo-slot probe failed for ")
            && out.contains("cdo-slot probe timed out after 30 s"),
        "{out}"
    );
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "{:?}",
        r.calls()
    );
    assert!(r.verdict().contains("\ntiming-wait 1 "), "{}", r.verdict());
}

/// ⟨TLS-267, sol r1⟩ land's slot token is its own: an inherited
/// CDO_SLOT_TOKEN (which a sibling may share, and whose hold land's release
/// would then end) is refused before anything is done.
///
/// Proof (2026-12-09, with Edit): the refusal removed -> red (land ran);
/// restored -> passed (proofs.md).
#[test]
fn land_refuses_an_inherited_slot_token() {
    let r = repo();
    let (code, text) = r.land(&["tools/tls-58-x"], &[("CDO_SLOT_TOKEN", "inherited")]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("CDO_SLOT_TOKEN is set"), "{text}");
    assert!(r.calls().is_empty(), "{:?}", r.calls());
    assert!(r.landing_branches().is_empty(), "{text}");
    assert_eq!(r.slot("x", &["status"]).1.trim(), "free");
}

/// ⟨TLS-267, sol r1⟩ A TERM during the timing-wait: the phase is closed
/// (flow-timings and verdict) with the signal as its reason.
///
/// Proof (2026-12-09, with Edit): the cleanup's timing-wait block removed ->
/// red; restored -> passed (proofs.md).
#[test]
fn land_gh_ci_term_during_the_timing_wait_closes_it() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(&r, &["--push", "tools/tls-58-x"], &[]);
    wait_for_out(&r, "land: released the CDO slot at ");
    let timer = other_timed_hold(&r);
    std::fs::write(r.gh_dir().join("views"), format!("{GH_GREEN}\n")).unwrap();
    wait_for_out(&r, "merge-and-push waits for the timing to end");
    // SAFETY: TERM to the land process this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = wait_at_most(&mut child, 60);
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    assert!(
        r.verdict().contains("\ntiming-wait 143 ")
            && r.verdict().contains(" - stopped:land got TERM"),
        "{}",
        r.verdict()
    );
    let ends = flow_ends(&r, "timing-wait");
    assert!(
        ends.iter()
            .any(|e| e.contains("\"stopped\":\"land got TERM\"")),
        "{ends:?}"
    );
    assert!(
        !r.calls().iter().any(|c| c.starts_with("merge-and-push")),
        "{:?}",
        r.calls()
    );
    // ⟨TLS-370⟩ The hold and its timing end with the process they are bound to;
    // release would refuse while the timing runs.
    drop(timer);
}

/// ⟨TLS-267, sol r1⟩ The timing-wait's two limits count awake time: with the
/// host "asleep" the whole time (a stand-in `host-suspended` whose monotonic
/// clock stands still while its suspended seconds rise), 5 s of failing
/// probes (LAND_GH_ERR_S 3) and then 5 s of another owner's timing
/// (LAND_SLOT_TIMEOUT_S 3) stop nothing: the landing passes.
///
/// Proof (2026-12-09, with Edit): each limit on wall time (`SECONDS`) -> red;
/// restored -> passed (proofs.md).
#[test]
fn land_gh_ci_timing_wait_counts_awake_time() {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    let w = r.root.join("wbin");
    std::fs::create_dir_all(&w).unwrap();
    let t0 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let hs = w.join("host-suspended");
    std::fs::write(
        &hs,
        format!(
            "#!/bin/sh\ns=$(($(date +%s) - {t0}))\n\
             if [ \"${{1:-}}\" = --clocks ]; then echo \"$s $((1000 + s)) 1000000000\"; \
             else echo \"$s\"; fi\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hs, std::fs::Permissions::from_mode(0o755)).unwrap();
    let land = wrapped_land(
        &r,
        "if [ \"$1\" = probe ]; then\n\
         [ -e \"$W/p0\" ] || date +%s > \"$W/p0\"\n\
         e=$(($(date +%s) - $(cat \"$W/p0\")))\n\
         if [ $e -lt 5 ]; then echo 'stub: probe broken' >&2; exit 1; fi\n\
         if [ $e -lt 10 ]; then echo 'held=1 own=0 timed=1'; echo 'timed by stub'; exit 0; fi\n\
         fi",
    );
    r.gh_answers(GH_LIST, &[GH_GREEN]);
    let mut child = spawn_gh_land_at(
        &r,
        &land,
        &["--push", "tools/tls-58-x"],
        &[("LAND_GH_ERR_S", "3"), ("LAND_SLOT_TIMEOUT_S", "3")],
    );
    let status = wait_at_most(&mut child, 60);
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(
        out.contains("merge-and-push waits for the timing to end"),
        "{out}"
    );
    assert!(
        r.calls()
            .contains(&"merge-and-push landing/tls58".to_string()),
        "{out}"
    );
    assert!(r.verdict().contains("\ntiming-wait 0 "), "{}", r.verdict());
}

/// ⟨TLS-228⟩ The remote branch: kept when someone moved it (the lease refuses
/// the delete; the landing still passes, master is pushed).
///
/// Proof (2026-12-03): the lease dropped from the delete -> red (it was
/// deleted); restored -> passed.
#[test]
fn land_gh_ci_deletes_only_the_branch_it_pushed() {
    let r = repo();
    let mv = format!(
        "git -C '{}' push -q --force origin master:refs/heads/landing/tls58",
        r.main.display()
    );
    let (code, text) = r.gh_land(
        &["--push", "tools/tls-58-x"],
        GH_LIST,
        &[GH_GREEN],
        &[("STUB_CDO_GATE_HOOK", &mv)],
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("remote landing/tls58 kept"), "{text}");
    assert_eq!(r.remote_branches(), ["landing/tls58"]);
}

/// A `--gh-ci` land started in the background (output to `<root>/out`).
fn spawn_gh_land(r: &Repo, args: &[&str], extra: &[(&str, &str)]) -> std::process::Child {
    let env = r.gh_env(extra);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut all = vec!["--gh-ci"];
    all.extend_from_slice(args);
    let out = std::fs::File::create(r.root.join("out")).unwrap();
    r.land_cmd(&r.scripts().join("land"), &all, &env)
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap()
}

/// Waits (at most 60 s) until `r.calls()` holds `what`.
fn wait_for_call(r: &Repo, what: &str) {
    let t0 = std::time::Instant::now();
    while !r.calls().iter().any(|c| c == what) {
        assert!(
            t0.elapsed().as_secs() < 60,
            "no call {what}: {:?}",
            r.calls()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// ⟨TLS-228, Fable r2 P2-A, sol r3⟩ land's own death is a safe stop, from the
/// push of landing/* on: TERM before cdo-gate started (here: land waits for
/// memory it will not get; TLS-230: was while agentflow ran) cancels the run,
/// deletes the pushed branch and lets the slot go; TERM while the dispatch runs
/// (TLS-230, Fable r2 P2-1) looks the run up afresh, cancels it and deletes the
/// branch; TERM while cdo-gate runs stops cdo-gate (its TERM trap ran) before
/// land exits, and the slot is free after.
///
/// Proof (2026-12-03 on the agentflow form, traps installed at the slot step;
/// 2026-12-04 on this one, with Edit, traps installed at cdo-gate's start, the
/// first step after the mem-wait): the traps installed late -> red (the first
/// case: land died of the TERM, nothing undone); the TERM trap dropped -> red
/// (the same); each restored -> passed. The dispatch case (2026-12-04, with
/// Edit): the four `trap` lines moved below the dispatch -> red (exit not 143:
/// land died of the TERM); restored -> passed.
#[test]
fn land_gh_ci_term_to_land_cleans_up() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(&r, &["tools/tls-58-x"], &[("LAND_MEM_MIN_GB", "999999")]);
    let t0 = std::time::Instant::now();
    while !std::fs::read_to_string(r.root.join("out"))
        .unwrap_or_default()
        .contains("land: mem-wait: MemAvailable")
    {
        assert!(
            t0.elapsed().as_secs() < 60,
            "land never reached its mem-wait"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // SAFETY: TERM to the land process this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    assert!(
        r.gh_calls().contains(&"gh run cancel 7".to_string()),
        "{out}"
    );
    assert!(r.remote_branches().is_empty(), "{out}");
    assert!(r.slot("x", &["status"]).1.contains("free"), "{out}");

    // TERM while the dispatch runs (the stub sits 2 s in `gh workflow run`).
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(
        &r,
        &["tools/tls-58-x"],
        &[("STUB_GH_DISPATCH_HOOK", "sleep 2")],
    );
    let t0 = std::time::Instant::now();
    while !r
        .gh_calls()
        .iter()
        .any(|c| c.starts_with("gh workflow run"))
    {
        assert!(t0.elapsed().as_secs() < 60, "land never dispatched");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // SAFETY: as above.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    let calls = r.gh_calls();
    let dispatch = calls
        .iter()
        .position(|c| c.starts_with("gh workflow run"))
        .unwrap();
    assert!(
        calls[dispatch..]
            .iter()
            .any(|c| c.starts_with("gh run list")),
        "no cancel lookup: {calls:?}"
    );
    assert!(calls.contains(&"gh run cancel 7".to_string()), "{calls:?}");
    assert!(r.remote_branches().is_empty(), "{out}");

    r.reset_calls();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let hook = "trap 'echo cdo-got-TERM >> \"$STUB_LOG\"; exit 143' TERM; \
                echo cdo-ready >> \"$STUB_LOG\"; sleep 60 & wait";
    let mut child = spawn_gh_land(&r, &["tools/tls-59-x"], &[("STUB_CDO_GATE_HOOK", hook)]);
    wait_for_call(&r, "cdo-ready");
    // SAFETY: as above.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    assert!(r.calls().contains(&"cdo-got-TERM".to_string()), "{out}");
    assert!(r.slot("x", &["status"]).1.contains("free"), "{out}");
    let ends = flow_ends(&r, "cdo");
    assert!(
        ends.iter()
            .any(|e| e.contains("\"stopped\":\"land got TERM\"")),
        "{ends:?}"
    );
}

/// ⟨TLS-228, Fable r2 P2-B⟩ Stopping cdo-gate waits for its whole process tree:
/// a child that ignores TERM is KILLed after LAND_CDO_STOP_S, and land does not
/// let the slot go (it does not exit) before that child is gone.
///
/// Proof (2026-12-03): stop_tree waiting for the leader's PID only -> red (no
/// KILL: the TERM-proof child was left); restored -> passed.
#[test]
fn land_gh_ci_waits_for_cdo_gates_whole_tree() {
    let r = repo();
    let pidfile = r.root.join("child.pid");
    let hook = format!(
        "(trap '' TERM; exec sleep 77) & echo $! > '{}'; trap 'exit 143' TERM; wait",
        pidfile.display()
    );
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_PENDING, GH_PENDING, GH_PENDING, GH_RED],
        &[("STUB_CDO_GATE_HOOK", &hook), ("LAND_CDO_STOP_S", "2")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("cdo-gate still runs 2 s after TERM: KILL"),
        "{text}"
    );
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Gone, or a zombie nobody reaped yet.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    assert!(
        stat.is_empty() || stat.split(") ").nth(1).is_some_and(|s| s.starts_with('Z')),
        "the TERM-proof child outlived land: {stat}"
    );
}

/// ⟨TLS-228, sol r3⟩ A TERM that arrives while the push of landing/* runs:
/// the push may have made the branch, so the cleanup tries the delete.
///
/// Proof (2026-12-03): push_called set after the push returns -> red (the
/// branch stayed on origin); restored -> passed. (Also red with the traps
/// installed at the slot step.)
#[test]
fn land_gh_ci_term_during_the_push_deletes_the_branch() {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    let hook = r.root.join("origin.git/hooks/pre-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\ntouch \"$STUB_GH_DIR/pushing\"\nsleep 3\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let mut child = spawn_gh_land(&r, &["tools/tls-58-x"], &[]);
    let t0 = std::time::Instant::now();
    while !r.gh_dir().join("pushing").exists() {
        assert!(t0.elapsed().as_secs() < 60, "the push never started");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // SAFETY: TERM to the land process this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    std::fs::remove_file(&hook).unwrap();
    assert!(r.remote_branches().is_empty(), "{out}");
}

/// ⟨TLS-228, code r1 (Fable P2-1, sol)⟩ A second signal while land undoes is
/// ignored: land still waits out cdo-gate's whole tree (a TERM-proof child is
/// KILLed), cancels the run and deletes the branch, then exits 143.
///
/// Proof (2026-12-04): gh_cleanup's `trap '' HUP INT TERM` back to `trap -
/// ...` (default) -> red (the second TERM killed land mid-cleanup); restored
/// -> passed.
#[test]
fn land_gh_ci_ignores_a_second_signal_while_it_undoes() {
    let r = repo();
    r.gh_answers(GH_LIST, &[GH_PENDING]);
    let pidfile = r.root.join("child.pid");
    // The child names itself once it is TERM-proof; `exec` keeps the pid.
    let hook = format!(
        "trap 'exit 143' TERM; sh -c 'trap \"\" TERM; echo $$ > \"$0\"; exec sleep 77' '{}' & wait",
        pidfile.display()
    );
    let mut child = spawn_gh_land(
        &r,
        &["tools/tls-58-x"],
        &[("STUB_CDO_GATE_HOOK", &hook), ("LAND_CDO_STOP_S", "3")],
    );
    let t0 = std::time::Instant::now();
    while !std::fs::read_to_string(&pidfile).is_ok_and(|s| s.ends_with('\n')) {
        assert!(
            t0.elapsed().as_secs() < 60,
            "cdo-gate's child never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // SAFETY: TERM to the land process this test started, twice.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    std::thread::sleep(std::time::Duration::from_secs(1));
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    let out = std::fs::read_to_string(r.root.join("out")).unwrap();
    assert_eq!(status.code(), Some(143), "{out}");
    assert!(
        out.contains("cdo-gate still runs 3 s after TERM: KILL"),
        "{out}"
    );
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    assert!(
        stat.is_empty() || stat.split(") ").nth(1).is_some_and(|s| s.starts_with('Z')),
        "the TERM-proof child outlived land: {stat}"
    );
    assert!(
        r.gh_calls().contains(&"gh run cancel 7".to_string()),
        "{out}"
    );
    assert!(r.remote_branches().is_empty(), "{out}");
}

/// ⟨TLS-228, sol code r1⟩ A push of landing/* that origin took but whose
/// answer never came (here: origin's post-receive outlasts LAND_GH_CALL_S, so
/// the push is stopped after the ref moved) fails the landing AND deletes the
/// branch.
///
/// Proof (2026-12-04): `push_called=0` after a failed push restored -> red
/// (the branch stayed on origin); restored -> passed.
#[test]
fn land_gh_ci_deletes_a_branch_a_failed_push_made() {
    use std::os::unix::fs::PermissionsExt;
    let r = repo();
    // Only the first push waits (the cleanup's delete must not).
    let hook = r.root.join("origin.git/hooks/post-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\nm=\"$STUB_GH_DIR/slow-once\"\n[ -e \"$m\" ] || { touch \"$m\"; sleep 6; }\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_GREEN],
        &[("LAND_GH_CALL_S", "2")],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("FAIL at push-landing"), "{text}");
    assert!(r.remote_branches().is_empty(), "{text}");
}

/// ⟨TLS-228, code r1 (Fable P2-2, sol)⟩ The cleanup finds cdo-gate from the pid
/// file its starter writes, not only from the variable land sets after the
/// start: a signal between the two still stops it. The window is too short
/// to hit from a test, so the proof takes the variable away.
///
/// Proof (2026-12-04): `cdo_sid=$(pid_from ...)` in the loop replaced by
/// `cdo_sid=""` -> this test still passed (the cleanup read cdo.pid); then
/// also the cleanup's read of cdo.pid dropped -> red (cdo-gate never got
/// TERM); both restored -> passed.
#[test]
fn land_gh_ci_cleanup_finds_cdo_gate_by_its_pid_file() {
    let r = repo();
    let hook = "trap 'echo cdo-got-TERM >> \"$STUB_LOG\"; exit 143' TERM; sleep 60 & wait";
    let (code, text) = r.gh_land(
        &["tools/tls-58-x"],
        GH_LIST,
        &[GH_PENDING, GH_PENDING, GH_PENDING, GH_RED],
        &[("STUB_CDO_GATE_HOOK", hook)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        r.calls(),
        ["cdo-gate --skip-proven /cdo-ws", "cdo-got-TERM"],
        "{text}"
    );
}

/// ⟨TLS-349⟩ The two-step rule: a landing that changes a file of cdo-slot's
/// SLOT_FILES together with a caller (here scripts/cdo-gate) is refused, naming the
/// files, in a dry run, and in a real run before anything is merged or the slot taken.
///
/// Proof: see /work/.al-sem/tools-notes/tls349/proofs-v2.md.
#[test]
fn land_refuses_a_slot_file_change_beside_its_callers() {
    let r = repo();
    r.branch(
        "tools/tls-349-a",
        &[
            ("scripts/cdo-slot", b"slot\n"),
            ("scripts/cdo-gate", b"gate\n"),
        ],
    );
    let named =
        "the slot file(s) scripts/cdo-slot together with cdo-slot's caller(s) scripts/cdo-gate";
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-a"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(&format!("REFUSE: refused: the landing changes {named}")),
        "{text}"
    );
    assert!(
        text.contains(
            "a slot-file change lands before the callers that need it, in a landing of its own"
        ),
        "{text}"
    );
    let (code, text) = r.land(&["tools/tls-349-a"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(named), "{text}");
    assert!(
        text.contains("nothing was merged, and the CDO slot was not taken"),
        "{text}"
    );
    assert!(r.calls().is_empty() && r.landing_branches().is_empty());
}

/// ⟨TLS-349⟩ A slot-file change lands with tests, docs, CHANGELOG.md and CLAUDE.md
/// beside it; a caller changed without any slot file meets no such rule.
#[test]
fn land_lets_a_slot_file_change_land_with_tests_and_docs() {
    let r = repo();
    let entry = changelog("### Fixed (TLS-349)\n\n- slot\n\n", "- old");
    r.branch(
        "tools/tls-349-b",
        &[
            ("scripts/cdo-slot", b"slot\n"),
            ("scripts/mem-floor", b"floor\n"),
            ("tests/tooling/x.rs", b"x\n"),
            ("docs/n.md", b"x\n"),
            ("CHANGELOG.md", entry.as_bytes()),
            ("CLAUDE.md", b"x\n"),
        ],
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-b"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("slot file"), "{text}");
    r.branch("tools/tls-349-c", &[("scripts/cdo-gate", b"gate\n")]);
    let (_, text) = r.land(&["--dry-run", "tools/tls-349-c"], &[]);
    assert!(!text.contains("slot file"), "{text}");
}

/// ⟨TLS-349⟩ Only the callers count: a slot-file change lands beside gate-env,
/// gate-inert and an edit inside cdo-gate's pass_scripts table; an edit of cdo-gate
/// outside that table, beside a slot file, is refused naming cdo-gate.
///
/// Proof: see /work/.al-sem/tools-notes/tls349/proofs-v2.md.
#[test]
fn land_lets_a_slot_file_change_land_beside_non_callers_and_the_table() {
    let r = repo();
    // Master's cdo-gate gets the table's two bounds (and origin and the gate follow).
    let gate = |all: &str, after: &str| {
        format!(
            "#!/bin/sh\necho \"cdo-gate $*\" >> \"$STUB_LOG\"\n\
             # Section 2's table: the scripts a test phase runs.\n\
             pass_scripts_all=({all})\npass_scripts_output=()\n\
             pass_scripts_none=(scripts/cdo-speed)\n# {after}\nexit 0\n"
        )
    };
    std::fs::write(
        r.main.join("scripts/cdo-gate"),
        gate("scripts/cdo-gate", "after"),
    )
    .unwrap();
    git::run(&r.main, &["commit", "-qam", "cdo-gate with its table"]);
    git::run(&r.main, &["push", "-q", "origin", "master"]);
    git::run(&r.gate, &["checkout", "-q", "--detach", "master"]);
    let inside = gate("scripts/cdo-gate scripts/x", "after");
    r.branch(
        "tools/tls-349-d",
        &[
            ("scripts/cdo-slot", b"slot\n"),
            ("scripts/gate-env", b"env\n"),
            ("scripts/gate-inert", b"inert\n"),
            ("scripts/cdo-gate", inside.as_bytes()),
        ],
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-d"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("slot file"), "{text}");
    let outside = gate("scripts/cdo-gate", "later");
    r.branch(
        "tools/tls-349-e",
        &[
            ("scripts/cdo-slot", b"slot\n"),
            ("scripts/cdo-gate", outside.as_bytes()),
        ],
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-e"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("with cdo-slot's caller(s) scripts/cdo-gate:"),
        "{text}"
    );
    // A user's color.diff=always colours the hunk headers: the outside edit must
    // still be refused, never read as "no hunk outside the table" (sol r2 #1). In
    // the repo's config: land unsets git's per-command config variables at start.
    git::run(&r.gate, &["config", "color.diff", "always"]);
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-e"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("with cdo-slot's caller(s) scripts/cdo-gate:"),
        "{text}"
    );
}

/// ⟨TLS-349⟩ The changed paths are read NUL-delimited: a non-ASCII docs path (which
/// git quotes on a line) lands beside a slot file, and beside a slot file and a
/// caller the refusal still names exactly those two.
///
/// Proof: see /work/.al-sem/tools-notes/tls349/proofs-v2.md.
#[test]
fn land_reads_changed_paths_nul_delimited() {
    let r = repo();
    let odd = "docs/naïve résumé.md";
    r.branch(
        "tools/tls-349-f",
        &[("scripts/cdo-slot", b"slot\n"), (odd, b"x\n")],
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-f"], &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("slot file"), "{text}");
    r.branch(
        "tools/tls-349-g",
        &[
            (odd, b"x\n"),
            ("scripts/cdo-slot", b"slot\n"),
            ("scripts/ci-steps", b"steps\n"),
        ],
    );
    let (code, text) = r.land(&["--dry-run", "tools/tls-349-g"], &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(
            "the slot file(s) scripts/cdo-slot together with cdo-slot's caller(s) scripts/ci-steps:"
        ),
        "{text}"
    );
}

/// ⟨TLS-445⟩ The list of a branch's changed files carries git's status as its last element,
/// so land refuses when `git diff` fails and when the list is cut before that status (the
/// process substitution killed), and never reads either as an empty change. The old
/// `wait $!` on the process substitution raced ("not a child", 127) and failed good
/// branches. A good branch still lands (the TLS-349 rows above).
///
/// Breaks (/work/.al-sem/tools-notes/tls445/proofs.md): drop the `/rc=0` check -> the rows
/// fail; write the sentinel whatever git did -> the failing-git row fails; a bare `rc=0`
/// sentinel -> the `rc=0`-path row fails.
#[test]
fn land_refuses_a_change_whose_file_list_failed_or_was_cut() {
    let r = repo();
    r.branch("tools/tls-445-a", &[("scripts/cdo-slot", b"slot\n")]);
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let stub = r.root.join("bin").join("git");
    let path = r.bin_path();
    for (label, act) in [
        ("git fails", "exit 128"),
        // One name, then the process substitution's shell is gone before its sentinel. (The
        // product-path check's `diff A...B` passes through to the real git.)
        (
            "stream cut",
            "printf 'scripts/cdo-slot\\0'; kill -9 $PPID; exit 0",
        ),
        // A changed path that reads like a sentinel, then the cut: never success (review r1).
        (
            "a path named rc=0, cut",
            "printf 'rc=0\\0'; kill -9 $PPID; exit 0",
        ),
    ] {
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\ncase \"$*\" in *...*) ;; *'diff -z --no-renames --name-only'*) {act} ;; esac\nexec '{}' \"$@\"\n",
                real.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let (code, text) = r.land(&["--dry-run", "tools/tls-445-a"], &[("PATH", &path)]);
        assert_eq!(code, Some(1), "{label}: {text}");
        assert!(text.contains("cannot list the files"), "{label}: {text}");
        std::fs::remove_file(&stub).unwrap();
    }
}

/// ⟨TLS-445⟩ No script waits on a process substitution: `wait $!` within two lines after a
/// line with `<(` (bash may have reaped it already: "not a child", 127). Break: put land's
/// old `wait $!` back -> this fails naming scripts/land. It sees only that literal shape: a
/// `pid=$!` waited on later (`wait "$pid"`) is not caught (card TLS-456).
#[test]
fn no_script_waits_on_a_process_substitution() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    let mut stack = vec![root.join("scripts")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let lines: Vec<&str> = text.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                let waits = l.contains("wait $!") || l.contains("wait \"$!\"");
                if waits
                    && lines[i.saturating_sub(2)..i]
                        .iter()
                        .any(|p| p.contains("<("))
                {
                    found.push(format!("{}:{}", p.display(), i + 1));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "wait on a process substitution: {found:?}"
    );
}
