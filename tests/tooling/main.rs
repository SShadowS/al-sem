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

// ⟨TLS-308 r2⟩ Linux only: every test builds ELF stubs (`elf_stub`, Linux only), and
// cdo-before-after runs cdo-speed, which reads /proc.
#[cfg(target_os = "linux")]
mod before_after;
#[cfg(unix)]
mod cdo_slot;
#[cfg(unix)]
mod changelog_merge;
#[cfg(target_os = "linux")]
mod elf_stub;
mod gate_scripts;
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
