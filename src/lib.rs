//! Library target for benchmarks. The binary continues to use `main.rs`.
//!
//! This file exists primarily so `criterion` benches can import telemetry
//! types via the crate name. Adding more modules here is fine, but be aware
//! that any module declared in both `lib.rs` and `main.rs` becomes a
//! duplicate compilation — keep this small.
//!
//! `config` is included alongside `telemetry` because `telemetry/mod.rs`
//! references `crate::config::TelemetryFileConfig`. Without it, the lib
//! crate cannot compile.

/// Code-quality metrics (cyclomatic complexity, quality score, findings) over
/// the owned IR (T3 Task 12 fix-wave): promoted from a binary-only `main.rs`
/// module to a library module because `src/lsp/lens.rs`/`diagnostics.rs`
/// need its `routine_complexity_ir`/`is_framework_invocation_attribute`
/// helpers. `main.rs` re-exports this alongside `config`/`telemetry`/`lsp`
/// (same pattern, see that comment below) instead of declaring its own
/// `mod analysis;`.
pub mod analysis;
/// Owned-buffer `.app` acquisition: one image per package, every product built
/// from it — see the module doc.
pub mod app_image;
pub mod app_package;
/// Shared big-stack execution for anywhere the `al_syntax` lowerer runs (T2.1,
/// stack-overflow hardening) — see the module doc.
pub mod big_stack;
/// Bounded-read helper shared by every zip/gzip decompression site (Task
/// T2.2, DoS hardening) — see the module doc.
pub mod capped_io;
/// The shared `CDO_WS` gate (skips without it, panics under
/// `ENFORCE_CDO_WS=1`), included verbatim like the integration tests do. The
/// lib's one copy: a second `#[path]` include of the same file is a clippy
/// error, so every lib test reaches it as `crate::cdo`.
#[cfg(test)]
#[path = "../tests/common/cdo.rs"]
pub(crate) mod cdo;
/// `scripts/cdo-gate`'s coverage guard, the static half: every test reads
/// the CDO workspace through [`cdo`] — see the module doc.
#[cfg(test)]
mod cdo_gate_coverage_tests;
/// The private store's counts, and the regen switch it reads, for the lib's CDO ratchets.
#[cfg(test)]
#[path = "../tests/common/cdo_goldens.rs"]
#[allow(dead_code)] // only its counts are used here
pub(crate) mod cdo_goldens;
/// No-op phase marks for the out-of-tree byte-census probe — see the module doc.
pub mod census_hook;
pub mod config;
pub mod dependencies;
pub mod engine;
/// The one file-stamp rule (length, mtime, ctime) the freshness checks share
/// (TLS-57) — see the module doc.
pub mod file_stamp;
/// The one-fold guard: case-fold calls in `src/engine` / `src/program` against
/// `tests/fold-allowlist.txt` (TLS-43) — see the module doc.
#[cfg(test)]
mod fold_guard_tests;
/// A fast, unkeyed hasher for the engine's hot maps (TLS-66) — see the module doc.
pub mod fxhash;
/// The one way to spawn `git`: without the repository variables a git hook
/// exports — see the module doc.
pub mod git_env;
/// Tree-sitter AL language bindings. Exposed from the library so additive
/// binaries (e.g. the R0 `aldump`) can parse without duplicating the `extern`
/// declaration. `main.rs` keeps its own `mod language;` for the LSP binary;
/// the duplicate compilation is benign and pre-existing in this repo.
pub mod language;
/// LSP-surface infrastructure for the program-engine-backed LSP server (the
/// T3 migration arc): position encoding, the def-surface/fingerprint model,
/// the `LspSnapshot`/`Updater`, and the request handlers/lens/diagnostics/
/// custom-request modules `server.rs` dispatches to. This IS the LSP
/// surface today — the legacy `graph`/`handlers`/`indexer`/`parser` pipeline
/// it replaced was deleted at T3 Task 17 (the differential harness that
/// licensed the deletion, and its CDO evidence, are recorded in CHANGELOG).
pub mod lsp;
/// `alsem mcp`: the MCP front end of the context server.
pub mod mcp;
pub mod program;
pub mod protocol;
/// The AL record-operation table both engines read.
pub mod record_ops;
#[cfg(test)]
#[path = "../tests/common/regen.rs"]
#[allow(dead_code)]
pub(crate) mod regen;
/// The `alsem` binary's global allocator (mimalloc; the engine child releases
/// freed large blocks to the OS) — see the module doc.
pub mod release_alloc;
pub mod snapshot;
/// The shared `.al` source decoder (lossy UTF-8, BOM dropped) — see the module doc.
pub mod source_text;
/// Per-user state locations, and the read-fallback that carries pre-rename installs.
pub mod state_paths;
/// The lib test binary's thread-gated counting allocator (T-phase-alloc).
#[cfg(test)]
pub(crate) mod test_alloc;
#[cfg(test)]
#[global_allocator]
static TEST_ALLOC: test_alloc::Counting = test_alloc::Counting;
pub mod telemetry;
/// `--analyze`'s per-`[Test]` assert counts (#253).
pub mod test_quality;
/// Core AL object-type enum shared between lib and binary targets.
pub mod types;
/// The exact-output wire codec of the context server (NDJSON frames, a CLI
/// answer's stdout as `stdoutText` or `stdoutFile`) — see the module doc.
pub mod wire;

/// What `--version` prints after the program's name: the version, and on a line of its own
/// (readers take the first) the grammar commit it was built with.
pub fn long_version() -> &'static str {
    static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        format!(
            "{}\ntree-sitter-al {}",
            env!("CARGO_PKG_VERSION"),
            al_syntax::language::GRAMMAR_COMMIT
        )
    });
    &TEXT
}
