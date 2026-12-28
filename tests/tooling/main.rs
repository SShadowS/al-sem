//! Umbrella test crate: the tests whose subject is a script under `scripts/`
//! (the gates, the CDO slot, land, cdo-before-after, the merge driver, the
//! suspend reader, ...), not engine output (TLS-238).
//!
//! They lived in the `cli` umbrella until TLS-238. Any edit there relinks the
//! `cli` binary, whose `output_cdo` tests cdo-gate's output phases run, so a
//! landing that changed only a script test reran those phases. A member here
//! links no engine test helper; only `tests/common/{clean_env,git,copy_dir}.rs`
//! are shared with `cli`, so an edit to one of those still relinks it.
//! No member mutates the process environment, so there is no `ENV_LOCK` here.

#[path = "../common/git.rs"]
mod git;

#[path = "../common/clean_env.rs"]
mod clean_env;

#[path = "../common/copy_dir.rs"]
mod copy_dir_file;
#[cfg(unix)] // its one caller, in gate_scripts, is unix-only
pub(crate) use copy_dir_file::copy_dir;

/// ⟨TLS-332⟩ `KILL_HOLDER` for the stub cargos: the script that kills the holder of a
/// target folder's heal locks and waits until it is gone.
#[cfg(unix)]
pub(crate) const KILL_HOLDER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/tooling/data/kill-holder.sh"
);

/// ⟨TLS-322⟩ `cmd` on a host whose `uname -m` says `machine` (`x86_64` or `aarch64`): a
/// stub on the PATH `cmd` has now, which hands every other call to the real one.
/// The scripts refuse some work off x86-64 (`ci-steps all`, a timed slot, ...) and the
/// laptop's gate runs this suite on arm64, so a test of that work says `x86_64`, and a
/// test of a refusal `aarch64`. Call it last: a later `PATH` replaces it.
#[cfg(unix)]
pub(crate) fn on_host<'a>(
    cmd: &'a mut std::process::Command,
    machine: &str,
) -> &'a mut std::process::Command {
    use std::os::unix::fs::PermissionsExt;
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real = std::env::split_paths(&path)
            .map(|d| d.join("uname"))
            .find(|p| p.is_file())
            .expect("no uname on PATH");
        // Removed when this test process exits.
        let dir = clean_env::throwaway_target().join("on-host");
        for m in ["x86_64", "aarch64"] {
            let stub = dir.join(m).join("uname");
            std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
            std::fs::write(
                &stub,
                format!(
                    "#!/bin/sh\n[ \"$*\" = -m ] && {{ echo {m}; exit 0; }}\nexec '{}' \"$@\"\n",
                    real.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    });
    let host = std::env::var("PATH").unwrap_or_default();
    let mut path = cmd
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v.map(|v| v.to_str().unwrap().to_owned()))
        .unwrap_or_else(|| host.clone());
    for m in ["x86_64", "aarch64"] {
        path = path.replace(&format!("{}:", dir.join(m).display()), "");
    }
    // After the test's own stub folders (a stub may drop the first folder to reach the
    // real tool), before the machine's.
    let own = path.strip_suffix(&host).unwrap_or_default();
    let rest = &path[own.len()..];
    cmd.env(
        "PATH",
        format!("{own}{}:{rest}", dir.join(machine).display()),
    )
}

/// ⟨TLS-357⟩ The `src/node-types.json` a fixture grammar commit of node-types `types` holds.
#[cfg(unix)]
pub(crate) fn node_types(types: &str) -> String {
    format!("[{{\"type\": \"{types}\"}}]\n")
}

/// ⟨TLS-357⟩ Commit `node_types(types)` (and `src/parser.c` = `tag`, so one node-types text
/// can make two commits) in the fixture grammar clone `grammar`; its commit.
#[cfg(unix)]
pub(crate) fn grammar_commit(grammar: &std::path::Path, tag: &str, types: &str) -> String {
    std::fs::create_dir_all(grammar.join("src")).unwrap();
    std::fs::write(grammar.join("src/node-types.json"), node_types(types)).unwrap();
    std::fs::write(grammar.join("src/parser.c"), tag).unwrap();
    git::run(grammar, &["add", "-A"]);
    git::run(grammar, &["commit", "-qm", tag]);
    let out = git::run(grammar, &["rev-parse", "HEAD"]).stdout;
    String::from_utf8(out).unwrap().trim().to_owned()
}

/// ⟨TLS-357⟩ Write into checkout `repo` (not committed) the two files a revision names its
/// grammar by: the CACHE_VERSION_GRAMMAR stamp naming `named` (a commit, or a hex prefix of
/// one) and the node-types sidecar of `node_types(types)`.
#[cfg(unix)]
pub(crate) fn stamp_grammar(repo: &std::path::Path, named: &str, types: &str) {
    use sha2::{Digest, Sha256};
    let stamp = repo.join("src/engine/gate/cache_prune.rs");
    std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
    std::fs::write(
        &stamp,
        format!(
            "pub const CACHE_VERSION_GRAMMAR: &str = \"tree-sitter-al-test-{named}-native\";\n"
        ),
    )
    .unwrap();
    let sidecar = repo.join("crates/al-syntax/src/raw/generated/node-types.sha256");
    std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
    let hex: String = Sha256::digest(node_types(types).as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(sidecar, format!("{hex}\n")).unwrap();
}

// ⟨TLS-308 r2⟩ Linux only: every test builds ELF stubs (`elf_stub`, Linux only), and
// cdo-before-after runs cdo-speed, which reads /proc.
#[cfg(target_os = "linux")]
mod before_after;
#[cfg(unix)]
mod board;
// The stub server1 runs `taskset`, `flock` and reads /proc/meminfo: Linux only.
#[cfg(target_os = "linux")]
mod build_host;
// Bash, git and sha256sum: unix only.
#[cfg(unix)]
mod cdo_slot;
#[cfg(unix)]
mod changelog_merge;
#[cfg(unix)]
mod do_ws;
#[cfg(target_os = "linux")]
mod elf_stub;
// flock(1) and bash: unix only.
#[cfg(unix)]
mod flow_mark;
mod gate_scripts;
// bash, flock-free; libc::kill for its TERM test.
#[cfg(unix)]
mod gh_gate;
mod grammar_cmd;
mod grammar_commit;
#[cfg(target_os = "linux")]
mod instr_count;
#[cfg(target_os = "linux")]
mod ir_cache_report_check;
#[cfg(unix)]
mod land_script;
mod nextest_groups;
mod nightly_pick;
mod nightly_publish;
mod perf_probe;
mod pipe_lint;
#[cfg(unix)]
mod privacy_scan;
#[cfg(target_os = "linux")]
mod prune_worktrees;
#[cfg(unix)]
mod python_guard;
#[cfg(unix)]
mod remote_gate;
#[cfg(unix)]
mod skip_proven;
#[cfg(unix)]
mod sleep_log_isolation;
mod suspend_log;
#[cfg(target_os = "linux")]
mod target_heal;
#[cfg(target_os = "linux")]
mod timed_host;
#[cfg(unix)]
mod verdict_check;
