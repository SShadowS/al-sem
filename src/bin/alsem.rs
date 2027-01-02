//! `alsem` — the future al-sem production CLI (the Rust port). Stage 1 ships the
//! `analyze` GATE path: `analyze <ws> --preset <name> --format sarif` byte-matches
//! the al-sem TS CLI's SARIF gate goldens.
//!
//! This is a NEW bin, separate from `aldump` (the R0 differential producer). It does
//! NOT touch the LSP shipping code.
//!
//! Output discipline: SARIF goes to stdout; errors go to stderr. The SARIF is written
//! followed by a trailing newline, matching al-sem's
//! `process.stdout.write(`${formatSarif(...)}\n`)`.

use std::io::IsTerminal;
use std::process::ExitCode;

/// The analyze path is allocation-bound end to end: an attributed 8020 profile
/// put **16.6 % of the whole run inside `free()` alone** (`gate.teardown` 13.8 %
/// plus `context.ctx_drop` 2.8 %), on top of allocation costs spread through
/// every other span. Swapping the platform allocator is therefore a global
/// multiplier on this workload, not a micro-optimization.
///
/// **Scoped to this binary on purpose.** A `#[global_allocator]` is
/// per-executable, so the library, the LSP server (`src/main.rs` — a long-lived
/// process with different allocator trade-offs, and unmeasured here), the benches
/// and every test target keep the platform default.
///
/// This does NOT excuse allocation churn — it makes a future churn regression
/// *cheaper*, and therefore harder to see. Keep counting allocations.
///
/// `ReleasingMiMalloc` is `mimalloc::MiMalloc` for every command but
/// `engine-host`, which turns on the release of freed large blocks (and,
/// under `--low-mem`, turns transparent huge pages off): `al_sem::release_alloc`,
/// the resident child's per-refresh RSS creep.
#[global_allocator]
static GLOBAL: al_sem::release_alloc::ReleasingMiMalloc = al_sem::release_alloc::ReleasingMiMalloc;

/// mimalloc's `purge_delay` option: freed OS pages are held for N milliseconds
/// before being returned (default 10). `alsem` sets it to 0 — purge immediately.
///
/// **This is load-bearing, not tuning.** With the default delay mimalloc is a
/// peak-RSS REGRESSION on a small workspace: DO measured 1,598 MB under the
/// platform allocator and 1,717 MB under mimalloc (+7.4 %). At 0 it measures
/// 1,577 MB — below the platform allocator — and BC Base App 8020 drops from
/// 5,320 MB to ~4,945 MB. The cost is real and paid knowingly: immediate purging
/// gives back roughly 7–9 % of the wall-clock win.
///
/// Re-measured 2026-11-18 (ENG-120, 1 and 10 ms against 0, on CDO and DO): no CPU gain near 3 %
/// and up to +12 % peak RSS on a small model; kept at 0. Numbers:
/// `docs/superpowers/notes/2026-11-18-eng120-purge-delay.md`. Do not re-run without a new reason.
///
/// `libmimalloc-sys` exports no constant for it (`mi_option_eager_commit_delay`,
/// its lower neighbour, is behind that crate's `v2` feature and so is unusable
/// here), so it is derived from `mi_option_use_numa_nodes`, which IS exported
/// unconditionally. Both the v2 and the v3 `mimalloc.h` run
/// `… purge_delay, use_numa_nodes, …`, so `purge_delay` is exactly one slot
/// below it. The const assertions pin the surrounding numbering against the two
/// unconditionally-exported neighbours; if the binding's option numbering ever
/// shifts, this fails to COMPILE rather than silently setting a different option.
///
/// The semantic check is the measurement: a wrong index cannot move peak RSS, and
/// this moves it to exactly the figure the `MIMALLOC_PURGE_DELAY=0` env-var
/// control run produces.
const MI_OPTION_PURGE_DELAY: libmimalloc_sys::mi_option_t =
    libmimalloc_sys::mi_option_use_numa_nodes - 1;
const _: () = assert!(
    libmimalloc_sys::mi_option_use_numa_nodes == 16
        && libmimalloc_sys::mi_option_limit_os_alloc
            == libmimalloc_sys::mi_option_use_numa_nodes + 1,
    "libmimalloc-sys' option numbering shifted — re-derive purge_delay's index \
     from mimalloc.h before trusting MI_OPTION_PURGE_DELAY"
);

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use al_sem::engine::batch::admission::{JobKind, admit};
use al_sem::engine::batch::claim;
use al_sem::engine::batch::job::{
    Failed, HandOff, Job, ViewUniverse, WorkspaceRead, WorkspaceReader,
};
use al_sem::engine::batch::manifest::{JobPaths, check_write_sets};
use al_sem::engine::batch::output::{JobOutput, WriteAction, replay};
use al_sem::engine::batch::plan_cx::{PlanCx, PlanReads};
use al_sem::engine::batch::worker::{
    WorkerBatch, WorkerInput, WorkerJob, Workers, report_peak, run_workers,
};
use al_sem::engine::batch::{JobLine, JobStreams, run_batch, run_standalone};
use al_sem::engine::compose::{Composed, Parent};
use al_sem::engine::follow_up::Surface;
use al_sem::engine::gate::cache_prune::{format_prune_report, prune_cache};
use al_sem::engine::gate::events::{EventsChainsOptions, EventsFanoutOptions, EventsJob};
use al_sem::engine::gate::events_contract::{EventsContractJob, EventsContractRequest};
use al_sem::engine::gate::events_table::{EventsTableJob, EventsTableRequest};
use al_sem::engine::gate::exit_code::{exit, parse_fail_on};
use al_sem::engine::gate::filter::Scope;
use al_sem::engine::gate::focus::{check_focus_conflicts, parse_focus};
use al_sem::engine::gate::presets::{preset_names, resolve_analyze_detectors};
use al_sem::engine::gate::run::{AnalyzeArgs, AnalyzeJob, OutputFormat, check_fail_on};
use al_sem::engine::gate::version::driver_version;
use al_sem::engine::l4::effect_query_cli::{Direction, QueryJob};
use al_sem::engine::l5::digest_cli::{
    ChangedAutoDetect, DiffRoot, DigestJob, DigestRequest, PathRoot, anchors_of,
    auto_detect_changed_with, decision_from_wire, decision_to_wire,
};
use al_sem::engine::l5::event_flow::Scope as EventScope;
use al_sem::engine::l5::fingerprint_cli::{
    FingerprintJob, FingerprintOptions, ShardMode, SpecifiedFlags, default_format,
    normalize_witness, reads_single_app, reject_illegal_combos, reject_inventory_only_combos,
    reject_shard_without_out, validate_roots,
};
use al_sem::engine::l5::prove::{ProveJob, is_question, question_ids};
use al_sem::program::inputs::{FileInput, RequestInputs, WorkspaceNeeds};
use clap::{Parser, Subcommand};
use std::sync::Arc;

const SEVERITY_VALUES: &[&str] = &["critical", "high", "medium", "low", "info"];

/// `--surface` (hidden): `cli` (the default) or `mcp` (output validation §6.1).
fn parse_surface(s: &str) -> Result<Surface, String> {
    Surface::parse(s).ok_or_else(|| format!("'{s}' is not a surface (cli | mcp)"))
}

#[derive(Parser)]
#[command(
    name = "al-sem",
    about = "Static semantic analysis engine for Microsoft Business Central AL code (Rust port)",
    version,
    long_version = al_sem::long_version()
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Analyze an AL workspace and emit findings (Stage 1: --format sarif).
    Analyze(AnalyzeCli),
    /// Digest an AL workspace: changed-root effect summary (cli-b/b1).
    ///
    /// Known limit: a write or an event marked as ruled out by literal arguments is judged on
    /// the one route listed for it. A second route into the same place, whose values nobody
    /// checked, can still run it.
    Digest(DigestCli),
    /// Prove an absence-safety question about a single routine (cli-b/b2).
    Prove(ProveCli),
    /// Explain a routine: its own rules (checks with their conditions and
    /// messages), what it writes, commits and raises, the page actions and
    /// tests that reach it, and what the engine could not see.
    Explain(ExplainCli),
    /// Fingerprint an AL workspace: root-classification capability summary (cli-b/b3).
    Fingerprint(FingerprintCli),
    /// Diff two capability snapshots (or workspaces): ABI/schema/events/capabilities/permissions (cli-b/b4).
    Diff(DiffCli),
    /// Event fan-out and chain reports (cli-c/c1).
    Events(EventsCli),
    /// Policy check + explain over rootClassifications + capabilities (cli-c/c2).
    Policy(PolicyCli),
    /// Inspect and maintain the dependency cache (cli-c/c3).
    Cache(CacheCli),
    /// Query the db-effect store: which routines touch a table, and what a
    /// routine's transitive db effects are.
    Query(QueryCli),
    /// Write the program's may-execute call graph as JSONL (schema
    /// `al-sem.callgraph` v1), for diff-scoped test selection.
    Graph(GraphCli),
    /// Which tests to run first for a change: the test scope (the
    /// workspace's own [Test] procedures and the sibling test apps, named,
    /// configured or discovered), each changed routine's status, the ranked
    /// tests that reach it, and whether the selection is complete (when not:
    /// run the whole suite as well, with the reasons). With `--events`: per
    /// workspace event publisher, the tests that reach one of its raises
    /// through product code, apart from tests that raise it from test code;
    /// a publisher no test reaches so is flagged.
    Tests(TestsCli),
    /// The impact of a change on the current revision: every changed line
    /// accounted first, then per changed routine who reaches it (callers,
    /// page actions by caption, event publishers, entries, external callers),
    /// its current effects and its tests. Current effects only: no base is
    /// built, so there is no before/after.
    Impact(ImpactCli),
    /// Run the commands of a JSON manifest: jobs of one batch on one
    /// workspace share one build. Prints one JSON line per job.
    ///
    /// One batch runs in this process. Two or more run in worker processes,
    /// at most four at once and at most two when a job is `policy check`: as
    /// many as fit a 28 GiB budget at the largest measured peak of the run's
    /// job kinds. The peak table is calibrated on one large workspace (CDO);
    /// a larger workspace needs it re-measured. The budget holds only for
    /// manifests no heavier than the measured shapes: many large-root digests
    /// on one workspace, or many large outputs that wait for a later job, can
    /// exceed it.
    Batch(BatchCli),
    /// The engine child of a context-server front end (internal): speaks the
    /// engine protocol on stdin/stdout (`al_sem::engine::host`).
    #[command(hide = true, name = "engine-host")]
    EngineHost(EngineHostCli),
    /// Ask one command through an engine child, as a front end does
    /// (internal): `alsem engine-ask -- <command line>` prints the answer's
    /// exact stdout and stderr and exits with its exit code.
    #[command(hide = true, name = "engine-ask")]
    EngineAsk(EngineAskCli),
    /// Serve the Model Context Protocol on stdin/stdout, for AI agents
    /// (Claude Code and others): explain, prove, digest and query as tools.
    ///
    /// The server speaks JSON-RPC 2.0, one JSON object per line; its logs go
    /// to stderr. Each tool call is run as the CLI command it names, by an
    /// engine child process (one per workspace and universe), and answers
    /// the CLI's exact output with its exit code: inline up to
    /// `maxInlineBytes` (default 64 KiB), else as a file. Tools:
    /// `alsem_explain` (default format human), `alsem_prove`, `alsem_digest`
    /// (always a file, with a summary), `alsem_query_effects`,
    /// `alsem_query_touches`, `alsem_tests` (a composite request: the
    /// production engine and one test-universe engine per test app),
    /// `alsem_impact` (a composite request too: the change accounted, its
    /// routines' callers, current effects and tests), `alsem_status`,
    /// `alsem_refresh`.
    ///
    /// Files go only into a private folder the server creates under
    /// `--output-root`; a tool's `out` must be inside it. The engine child
    /// keeps the built model: the first call on a workspace builds it, later
    /// calls answer from it, and an edit is picked up by an incremental
    /// refresh before the next answer (with the default `fresh`).
    ///
    /// Register it with Claude Code:
    /// `claude mcp add alsem -- alsem mcp --workspace <ws>`.
    Mcp(McpCli),
}

/// `McpCli` — arguments for `alsem mcp`.
#[derive(Parser)]
struct McpCli {
    /// The workspace of a tool call that names none (a call's `workspace`
    /// input overrides it).
    #[arg(long = "workspace")]
    workspace: Option<String>,

    /// Analyse workspaces alone by default (a call's `singleApp` overrides
    /// it). The default loads the dependencies each workspace requires.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The default freshness of a call: fresh (refresh first when an input
    /// changed) | latest-built (answer at once from the last build, marked
    /// stale, and refresh in the background) | verify (hash every input).
    #[arg(long = "freshness", default_value = "fresh")]
    freshness: String,

    /// The folder the server's output folder is created in (default
    /// `~/.al-sem/mcp-out`). Each server run makes its own private folder
    /// there; folders older than 24 hours are removed at start.
    #[arg(long = "output-root")]
    output_root: Option<String>,

    // The help names the defaults from `budget.rs`'s constants (engine
    // limits B8: a hand-written copy said 6G after the default became 8 GiB).
    #[arg(
        long = "memory-budget",
        help = format!(
            "Each engine child's memory budget (bytes, or with K, M or G; default {}), \
             capped by what --total-budget leaves",
            al_sem::engine::resident::budget::default_budget_text()
        )
    )]
    memory_budget: Option<String>,

    /// Start each engine child with --low-mem: it keeps no dependency syntax
    /// trees between revisions (less memory; a declaration-level edit parses
    /// the dependency files again).
    #[arg(long = "low-mem", default_value_t = false)]
    low_mem: bool,

    /// Seconds an engine child stays with nothing to do before it ends (the
    /// next call starts a new one, which builds again); 0 never.
    #[arg(long = "idle-timeout", default_value_t = al_sem::engine::resident::budget::DEFAULT_IDLE_TIMEOUT_SECS)]
    idle_timeout: u64,

    /// The most engine children alive at once (one per workspace and
    /// universe); a call for another ends the least recently used idle one.
    #[arg(long = "max-children", default_value_t = al_sem::mcp::DEFAULT_MAX_CHILDREN)]
    max_children: usize,

    /// The memory all engine children may budget together (bytes, or with
    /// K, M or G); default: --max-children times the per-child budget.
    #[arg(long = "total-budget")]
    total_budget: Option<String>,
}

/// `EngineHostCli` — arguments for `alsem engine-host` (context-server
/// design §7).
#[derive(Parser)]
struct EngineHostCli {
    // The help names the defaults from `budget.rs`'s constants (engine
    // limits B8: a hand-written copy said 6G after the default became 8 GiB).
    #[arg(
        long = "memory-budget",
        help = format!(
            "The memory budget (bytes, or with K, M or G): every build, fill and request's \
             trees reserve their estimated peak first, and evict or refuse (`budget`) when it \
             does not fit. Default {}",
            al_sem::engine::resident::budget::default_budget_text()
        )
    )]
    memory_budget: Option<String>,

    /// Keep no dependency syntax trees between revisions: less memory, and a
    /// declaration-level edit parses the dependency files again (cross-app
    /// only; a single-app session holds none either way).
    #[arg(long = "low-mem", default_value_t = false)]
    low_mem: bool,

    /// Build the sited graph (the may-execute graph, one edge per site) with
    /// every revision, for the questions about a routine's callers
    /// (agent-tasks design §1.2 M0-1).
    #[arg(long = "graph", default_value_t = false)]
    graph: bool,

    /// End after this many seconds with no request and no work (the front
    /// end starts a new child on its next request); 0 never ends.
    #[arg(long = "idle-timeout", default_value_t = al_sem::engine::resident::budget::DEFAULT_IDLE_TIMEOUT_SECS)]
    idle_timeout: u64,

    /// Test override of the grace after the idle notice (milliseconds).
    #[arg(long = "idle-grace-ms", hide = true)]
    idle_grace_ms: Option<u64>,

    /// Test override of the pre-model estimate's bytes per `.al` byte.
    #[arg(long = "estimate-per-al-byte", hide = true)]
    estimate_per_al_byte: Option<u64>,

    /// Test override of the pre-model estimate's floor (bytes).
    #[arg(long = "estimate-floor", hide = true)]
    estimate_floor: Option<u64>,
}

/// `EngineAskCli` — arguments for `alsem engine-ask`.
#[derive(Parser)]
struct EngineAskCli {
    /// The inline stdout cap in bytes; a larger stdout comes back as a file.
    #[arg(long = "max-inline")]
    max_inline: Option<u64>,

    /// Print the `session/ask` params this front end would send (its
    /// decisions and request files included) as JSON, and exit.
    #[arg(long = "params")]
    params: bool,

    /// The ask's freshness: fresh | latest-built | verify.
    #[arg(long = "freshness", default_value = "fresh")]
    freshness: String,

    /// The command line to ask, after `--`.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
    argv: Vec<String>,
}

/// `BatchCli` — arguments for `alsem batch <manifest>` (#277 D2.1).
#[derive(Parser)]
struct BatchCli {
    /// The manifest: `{"batches": [{"jobs": [...]}]}` or `{"jobs": [...]}`; a job
    /// is `{"argv": [...], "stdout": <path>, "stderr": <path>}`, both paths optional.
    manifest: String,

    /// The directory of the jobs' default stdout/stderr files (default: the
    /// manifest's directory).
    #[arg(long = "out-dir")]
    out_dir: Option<String>,

    /// Run batch `b` alone, as a worker of a parent run (#277 D2.5).
    #[arg(long, hide = true)]
    worker: Option<u32>,
}

/// `GraphCli` — arguments for `alsem graph <ws>`.
#[derive(Parser)]
struct GraphCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Write the JSONL to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Keep every routine of an app loaded from local source (a source-folder
    /// dependency) through pruning: true or false. Default: true when such an
    /// app is loaded (`meta.apps[].sourceRoot` names its folder).
    #[arg(long = "keep-local-sources")]
    keep_local_sources: Option<bool>,
}

/// `TestsCli` — arguments for `alsem tests <ws>` (agent-tasks design §4.2).
#[derive(Parser, Clone)]
struct TestsCli {
    /// Path to the AL workspace root (the production app).
    workspace: String,

    /// A changed routine (the selector grammar of `explain --routine`).
    /// Repeatable.
    #[arg(long = "routine")]
    routine: Vec<String>,

    /// A changed file (workspace-relative): every routine in it. Repeatable.
    #[arg(long = "file")]
    file: Vec<String>,

    /// A unified diff (a file, or `-` for stdin): the routines it touches. An
    /// absolute path below the workspace names that file.
    #[arg(long = "diff")]
    diff: Option<String>,

    /// The folder the diff's paths are relative to (as `digest --diff-root`).
    /// An absolute path below the workspace names that file under any root.
    #[arg(long = "diff-root")]
    diff_root: Option<String>,

    /// A sibling test app's folder (repeatable). Replaces `testApps` in
    /// `.al-sem.json` and auto-discovery.
    #[arg(long = "test-app")]
    test_app: Vec<String>,

    /// ENG-255: instead of a change, every workspace event publisher (one
    /// per event id; publishers in a `Subtype = Test` codeunit are counted,
    /// not listed): the tests that reach one of its raises THROUGH PRODUCT
    /// CODE, the tests that only raise it from test code or dependency code,
    /// and a status: reached, reached-conditional (only through an inexact
    /// raise, a named open site or a runtime-editable page), never raised in
    /// product code (FLAGGED), analysis incomplete (with the reasons, not
    /// flagged), no resolved path (only through the universal hub, FLAGGED)
    /// or no known path (FLAGGED). A flag is advisory: exit 0. Exit 2 when an
    /// `--event` names no workspace publisher, or when there is no test code
    /// at all (no workspace [Test] procedure and no test app: unlike `alsem
    /// tests`, every publisher would be flagged). Refuses --routine, --file,
    /// --diff, --tier, --max-tests and --schema. JSON: `al-sem.tests-events/1`.
    #[arg(long = "events", default_value_t = false)]
    events: bool,

    /// With `--events`: only this event (a name or an event id). Repeatable.
    #[arg(long = "event")]
    event: Vec<String>,

    /// Which tests `run first` lists: local (default: every hop in the
    /// workspace or a test app), dependency (also paths through dependency
    /// code), all (also paths over open sites).
    #[arg(long = "tier")]
    tier: Option<String>,

    /// List at most N tests in `runFirst` (the counts stay whole).
    #[arg(long = "max-tests")]
    max_tests: Option<usize>,

    /// Output format: human | json (`al-sem.tests/3`). In a path, `[possible]`
    /// stands before a procedure that a call may run, where the call is not
    /// decided (JSON: its index in `pathPossible`).
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// `2`: the `al-sem.tests/2` JSON document, kept for one release after
    /// version 3; `1`: the version 1 document. The default is 3.
    #[arg(long = "schema", value_parser = parse_tests_schema)]
    schema: Option<u32>,

    /// Resolve the changed routines in the workspace alone.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Write to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Internal: one part of the answer (`roots` in the production universe,
    /// `select` in a test universe), as JSON.
    #[arg(long = "part", hide = true)]
    part: Option<String>,

    /// Internal (TLS-253): ask the parent (`alsem mcp`) for each part over
    /// stdin/stdout and send it the answer (`engine::compose`).
    #[arg(long = "parts-from-parent", hide = true, default_value_t = false)]
    parts_from_parent: bool,

    /// Internal (`--part select`): the production app's folder, injected as a
    /// source dependency of the test app.
    #[arg(long = "production-root", hide = true)]
    production_root: Option<String>,

    /// Internal (`--part select`).
    #[arg(long = "production-app-id", hide = true)]
    production_app_id: Option<String>,

    /// Internal (`--part select`).
    #[arg(long = "test-app-id", hide = true)]
    test_app_id: Option<String>,

    /// Internal (`--part select`): how the app was found.
    #[arg(long = "found", hide = true)]
    found: Option<String>,

    /// Internal (`--part select`): a changed root's StableRoutineId.
    #[arg(long = "root-id", hide = true)]
    root_id: Vec<String>,

    /// Internal (`--part select`): a routine probed apart (impact's nearest
    /// tested caller); it never joins the selection.
    #[arg(long = "probe-id", hide = true)]
    probe_id: Vec<String>,

    /// Internal (`--part event-select`): opens publisher number k (by
    /// position) with its first StableRoutineId.
    #[arg(long = "publisher", hide = true)]
    publisher: Vec<String>,

    /// Internal (`--part event-select`): `<k>:<StableRoutineId>`, another
    /// `#if` arm of publisher k.
    #[arg(long = "publisher-arm", hide = true)]
    publisher_arm: Vec<String>,

    /// Internal (`--part event-select`): `<class>:<k>:<StableRoutineId>`, a
    /// raiser of publisher k.
    #[arg(long = "raiser", hide = true)]
    raiser: Vec<String>,
}

/// `ImpactCli` — arguments for `alsem impact <ws>` (agent-tasks design §8).
#[derive(Parser, Clone)]
struct ImpactCli {
    /// Path to the AL workspace root.
    #[arg(required = true)]
    workspace: Option<String>,

    /// Print the human answer of a saved `--format json` answer (a file, or
    /// `-` for stdin): the text the same request printed, from the JSON alone
    /// (TLS-249). Takes no other argument; the exit code is the answer's.
    #[arg(long = "from-json", exclusive = true)]
    from_json: Option<String>,

    /// A changed routine (the selector grammar of `explain --routine`).
    /// Repeatable.
    #[arg(long = "routine")]
    routine: Vec<String>,

    /// A changed file (workspace-relative): every routine in it. Repeatable.
    #[arg(long = "file")]
    file: Vec<String>,

    /// A unified diff (a file, or `-` for stdin): every changed line. An
    /// absolute path below the workspace names that file.
    #[arg(long = "diff")]
    diff: Option<String>,

    /// The folder the diff's paths are relative to (as `digest --diff-root`).
    /// An absolute path below the workspace names that file under any root.
    #[arg(long = "diff-root")]
    diff_root: Option<String>,

    /// Internal (`--part main --diff` only): the live workspace's anchors for a
    /// base run on a copy (#363 spec §5). Replaces the anchors the decision
    /// would build; repeatable, in order.
    #[arg(long = "path-anchor", hide = true)]
    path_anchor: Vec<String>,

    /// Compare the working tree with the merge base of REV and HEAD
    /// (committed, staged, unstaged and untracked .al files): the base is
    /// built from that commit's files under the current packages and each
    /// changed routine's behavior is compared. With --diff, the diff is the
    /// change and its pre-images must match the merge base.
    #[arg(long = "base")]
    base: Option<String>,

    /// With --base: no base build, current effects only (no before/after).
    #[arg(long = "no-delta", default_value_t = false)]
    no_delta: bool,

    /// With --base: neither read nor write the impact-base cache
    /// (~/.al-sem/cache/impact-base/v2).
    #[arg(long = "no-base-cache", default_value_t = false)]
    no_base_cache: bool,

    /// A sibling test app's folder (repeatable), as `alsem tests --test-app`.
    #[arg(long = "test-app")]
    test_app: Vec<String>,

    /// Do not compute the tests (no test universe is built).
    #[arg(long = "no-tests", default_value_t = false)]
    no_tests: bool,

    /// Show at most N routines in the human output (default 20, fewer when
    /// the answer would pass 38 KiB; the JSON holds every one). Given, the
    /// size budget is off.
    #[arg(long = "max-roots")]
    max_roots: Option<usize>,

    /// More of each list per routine (callers, entries, publishers) and
    /// every hunk outside routines and every diagnostic.
    #[arg(long = "detail", default_value_t = false)]
    detail: bool,

    /// Assume no app outside the program depends on these apps: report no
    /// external callers.
    #[arg(long = "no-dependents", default_value_t = false)]
    no_dependents: bool,

    /// Output format: human | json (`al-sem.impact/1`). `[possible]` stands
    /// before a direct caller whose call is not decided (JSON: `possible`).
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Resolve in the workspace alone.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Write to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Internal: one part of the answer (`main` or `up`), as JSON.
    #[arg(long = "part", hide = true)]
    part: Option<String>,

    /// Internal (TLS-253): ask the parent (`alsem mcp`) for each part over
    /// stdin/stdout and send it the answer (`engine::compose`).
    #[arg(long = "parts-from-parent", hide = true, default_value_t = false)]
    parts_from_parent: bool,

    /// Internal (`--part up`): a changed root's StableRoutineId; with
    /// `--part main --summaries`, a routine summarized as well when present.
    #[arg(long = "root-id", hide = true)]
    root_id: Vec<String>,

    /// Internal (`--part up`, TLS-54): a roots.config entry as
    /// `<StableRoutineId>=<kind mask>`, from the main part's `configEntries`.
    #[arg(long = "config-entry", hide = true)]
    config_entry: Vec<String>,

    /// Internal (`--part main`): print each root's semantic summary, the
    /// contract snapshot and the packages read (a side of a before/after).
    #[arg(long = "summaries", hide = true, default_value_t = false)]
    summaries: bool,

    /// Internal (`--part main`, the base side): a folder whose package
    /// discovery is read as well (the current workspace's packages).
    #[arg(long = "package-root", hide = true)]
    package_root: Vec<String>,

    /// Internal (`--part main`, the base side): a source dependency read
    /// from disk.
    #[arg(long = "source-dep", hide = true)]
    source_dep: Vec<String>,
}

impl ImpactCli {
    /// The workspace (clap requires it unless `--from-json`, which takes no other argument).
    fn ws(&self) -> &str {
        self.workspace.as_deref().unwrap_or_default()
    }

    fn request(&self) -> al_sem::engine::impact::run::ImpactRequest {
        al_sem::engine::impact::run::ImpactRequest {
            workspace: self.ws().to_string(),
            routines: self.routine.clone(),
            files: self.file.clone(),
            diff: self.diff.is_some(),
            diff_root: self.diff_root.clone(),
            base: self.base.clone(),
            test_apps: self.test_app.clone(),
            single_app: self.single_app,
            tests: !self.no_tests,
            assume_no_dependents: self.no_dependents,
            detail: self.detail,
            delta: self.base.is_some() && !self.no_delta,
        }
    }
}

/// The selector and mode rules of `alsem impact` (spec §12.1), shared with
/// the MCP front end's wording: exactly one of routines, files, diff, base.
/// `--path-anchor` outside the base part (#363 spec §5).
const PATH_ANCHOR_SCOPE: &str =
    "al-sem: impact: --path-anchor is internal: it goes with --part main --diff only";

fn impact_modes(t: &ImpactCli) -> Result<(), String> {
    // `--base` with `--diff` is one mode: the diff against that base (B2).
    let modes = [
        !t.routine.is_empty(),
        !t.file.is_empty(),
        t.diff.is_some() || t.base.is_some(),
    ];
    if modes.iter().filter(|m| **m).count() != 1 {
        return Err(
            "al-sem: impact: give exactly one of --routine, --file, --diff or --base (--base with --diff compares the diff against that base)".into(),
        );
    }
    if t.diff_root.is_some() && t.diff.is_none() {
        return Err("al-sem: impact: --diff-root goes with --diff".into());
    }
    if !t.path_anchor.is_empty() {
        return Err(PATH_ANCHOR_SCOPE.into());
    }
    if (t.no_delta || t.no_base_cache) && t.base.is_none() {
        return Err("al-sem: impact: --no-delta and --no-base-cache go with --base".into());
    }
    if t.no_delta && t.diff.is_some() {
        return Err("al-sem: impact: --base with --diff is a before/after; --no-delta drops it (give --diff alone)".into());
    }
    Ok(())
}

impl TestsCli {
    /// The test universe a select part runs over.
    fn universe(&self) -> al_sem::engine::test_select::universe::TestUniverse {
        use al_sem::engine::test_select::universe::TestUniverse;
        let prod_id = self.production_app_id.clone().unwrap_or_default();
        match &self.production_root {
            Some(p) => TestUniverse::new(
                Path::new(&self.workspace),
                self.test_app_id.as_deref().unwrap_or(""),
                Path::new(p),
                &prod_id,
                self.found.as_deref().unwrap_or("auto"),
            ),
            None => TestUniverse::workspace(Path::new(&self.workspace), &prod_id),
        }
    }

    fn request(&self) -> al_sem::engine::test_select::run::TestsRequest {
        al_sem::engine::test_select::run::TestsRequest {
            workspace: self.workspace.clone(),
            routines: self.routine.clone(),
            files: self.file.clone(),
            diff: self.diff.clone(),
            diff_root: self.diff_root.clone(),
            test_apps: self.test_app.clone(),
            single_app: self.single_app,
            events: self.events,
            event_filter: self.event.clone(),
        }
    }
}

/// `QueryCli` — top-level `query` subcommand group (the db-effect query surface
/// over `l4::effect_query::DbEffectQuery`).
#[derive(Parser)]
struct QueryCli {
    #[command(subcommand)]
    command: QueryCommands,
}

#[derive(Subcommand)]
enum QueryCommands {
    /// Is a table touched by any DB action, transitively, up or down the call stack?
    Touches(QueryTouchesCli),
    /// A routine's complete transitive db-effect list, with `via` provenance.
    Effects(QueryEffectsCli),
}

/// `QueryTouchesCli` — arguments for `alsem query touches <ws> --table T`.
#[derive(Parser)]
struct QueryTouchesCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Table selector: a table NUMBER or NAME, an internal table id, or the
    /// literal `unknown` (the "effect is real, target table unresolved" bucket —
    /// not a table).
    #[arg(long = "table")]
    table: String,

    /// A field of `--table` (a name or a number): every code consumer of the
    /// field by use kind (read, write, validate, filter, key-use, load, calc,
    /// rule, metadata, copy-candidate, by-number), instead of the table's
    /// record operations. With `--from`, only the routine's cone (down) and
    /// its callers (up).
    #[arg(long = "field")]
    field: Option<String>,

    /// Scope the answer to one routine: internal id, StableRoutineId,
    /// `Object.Routine`, or a bare routine name. Omit for the workspace-global
    /// list (count reported first; the list is complete, never truncated).
    #[arg(long = "from")]
    from: Option<String>,

    /// down | up | both. `up` is the ancestor-scoped query — which transitive
    /// callers touch the table through OTHER branches. Requires --from.
    #[arg(long = "direction", default_value = "both")]
    direction: String,

    /// Every witness, the callers' included, and no fold. By default a caller
    /// list is counted (and, when the routine does not touch the table itself,
    /// one row per touching caller), and human lists are folded.
    #[arg(long = "all", default_value_t = false)]
    all: bool,

    /// Name every transitive caller (depth and location) without building
    /// their witnesses: the consumers of the touch, which `--all` lists only
    /// with every witness.
    #[arg(long = "callers", default_value_t = false)]
    callers: bool,

    /// One operation family in full (the workspace-global list only):
    /// `write` lists every record-write site (Insert, Modify, ModifyAll,
    /// Delete, DeleteAll, Rename), temporary records included and tagged
    /// with their temp state. No other value is accepted.
    #[arg(long = "op-family")]
    op_family: Option<String>,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so a dependency's tables are selectable.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Human output: the cited source line ±2 under each location.
    #[arg(long = "show-source", default_value_t = false)]
    show_source: bool,

    /// `3`: the 3.x JSON document (each row with its routine and witness
    /// inline), kept for one release after 4.0.0. `4`: the 4.2.0 document,
    /// kept for one release after 5.0.0. The default is 5.1.0.
    #[arg(long = "schema", value_parser = parse_query_schema)]
    schema: Option<u32>,
}

/// `--schema` of `alsem tests`: 1, 2 or 3.
fn parse_tests_schema(s: &str) -> Result<u32, String> {
    match s {
        "1" => Ok(1),
        "2" => Ok(2),
        "3" => Ok(3),
        other => Err(format!("unknown --schema {other}. Expected: 1, 2 or 3")),
    }
}

/// `--schema` of `alsem query`: 3, 4 or 5.
fn parse_query_schema(s: &str) -> Result<u32, String> {
    match s {
        "3" => Ok(3),
        "4" => Ok(4),
        "5" => Ok(5),
        other => Err(format!("unknown --schema {other}. Expected: 3, 4 or 5")),
    }
}

/// `QueryEffectsCli` — arguments for `alsem query effects <ws> --routine R`.
#[derive(Parser)]
struct QueryEffectsCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Routine selector: internal id, StableRoutineId, `Object.Routine`, or a
    /// bare routine name.
    #[arg(long = "routine")]
    routine: String,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so effects on a dependency's tables resolve.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Every operation in the human output (one line each), every table and
    /// every loaded dependency app; the JSON always holds every row. A row
    /// marked `ruled out` (JSON `ruledOut`) is one no known route runs: a call
    /// whose target is unknown and an app that is not loaded are not covered.
    #[arg(long = "all", default_value_t = false)]
    all: bool,

    /// Human output: the cited source line ±2 under each location.
    #[arg(long = "show-source", default_value_t = false)]
    show_source: bool,

    /// `3`: the 3.x JSON document (each row with its routine inline), kept
    /// for one release after 4.0.0. `4`: the 4.2.0 document, kept for one
    /// release after 5.0.0. The default is 5.1.0.
    #[arg(long = "schema", value_parser = parse_query_schema)]
    schema: Option<u32>,
}

/// `PolicyCli` — top-level `policy` subcommand group.
#[derive(Parser)]
struct PolicyCli {
    #[command(subcommand)]
    command: PolicyCommands,
}

#[derive(Subcommand)]
enum PolicyCommands {
    /// Check an AL workspace against a policy (bundled default, auto-detected, or --policy).
    /// Exits 0 also when a rule is violated or could not be judged: read the output.
    /// Its list "Not judged" leaves out what `onUnknown: fail-closed` reports as a finding.
    /// A finding for a rule on an HTTP method is "possible" when alsem couldn't prove that the
    /// procedure with the call sends with that method on every run that isn't stopped by an error or by
    /// the `Quit`, `Skip` or `Break` of a running report or XMLport. That doesn't mean it is unlikely,
    /// and it counts as a match. Not counted is a run that sends nothing because of a test for an empty
    /// text or for a setup record, because a list has no entry, or in another build. A condition in a
    /// caller isn't looked at. When only a configured workflow reaches the rule's methods, the finding
    /// is sure if the workflow surely sends one of them. When other code may send one of the rule's
    /// methods, but surely sends none, the finding is "possible", and also names a workflow that surely
    /// sends one. For `Client.Send` the method is `Send`: alsem doesn't read the method set in the
    /// request. A finding is "possible" too when all that matches is an error that a call raises only
    /// for some values (`Token.AsObject()`, `List.Get(N)`, a division). Code that checks the value
    /// first isn't read. No rule can ask for these errors: only one that can match without a
    /// `capability.op` or `capability.resourceKind` finds them.
    /// A rule on `capability.via` asks for the first step that the procedure itself takes towards an
    /// effect: `self` when it does it itself, `call`, `object-run`, `event-dispatch` or
    /// `implicit-trigger`. A call into another app is `call` too, and so is raising an event: the call
    /// goes to the publisher. No step is `dependency` today. A procedure can reach one effect by several
    /// kinds of step. In `when` one that fits is enough. `except` lets the procedure pass only when it
    /// allows each of them. What the procedure does itself counts as `self` alone, also when a call
    /// leads back to it, unless the effect depends on what the caller passes.
    Check(PolicyCheckCli),
    /// Explain a single policy rule (rule summary + normalized AST).
    Explain(PolicyExplainCli),
}

/// `PolicyCheckCli` — arguments for `alsem policy check <ws>`.
#[derive(Parser)]
struct PolicyCheckCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Path to an explicit policy YAML file (overrides auto-detect / default).
    #[arg(long = "policy")]
    policy: Option<String>,

    /// Disable policy entirely (policySource "disabled", 0 rules).
    #[arg(long = "no-policy", default_value_t = false)]
    no_policy: bool,

    /// Output format: human | json | sarif. Defaults to human. human and json say how many procedures pass
    /// a rule although alsem didn't see everything they run (json: `passedNotFullySeen`); sarif doesn't.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Exit 1 if any analyzer error-severity diagnostic.
    #[arg(long, default_value_t = false)]
    strict: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so rules see a dependency's table names and
    /// the facts its code adds, at more memory and time. With `--single-app` a
    /// procedure passes also when it calls code of another app that breaks the rule,
    /// or may break it.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,
}

/// `PolicyExplainCli` — arguments for `alsem policy explain <rule>`.
#[derive(Parser)]
struct PolicyExplainCli {
    /// The rule id to explain.
    rule: String,

    /// Path to the AL workspace root (for auto-detecting al-sem.policy.yaml). Defaults to ".".
    #[arg(long = "workspace", default_value = ".")]
    workspace: String,

    /// Path to an explicit policy YAML file (overrides auto-detect / default).
    #[arg(long = "policy")]
    policy: Option<String>,

    /// Output format: IGNORED (explain is always human + the AST block). Accepted
    /// for CLI compatibility with `policy check`.
    #[arg(long = "format", default_value = "human")]
    format: String,
}

/// `CacheCli` — top-level `cache` subcommand group.
#[derive(Parser)]
struct CacheCli {
    #[command(subcommand)]
    command: CacheCommands,
}

#[derive(Subcommand)]
enum CacheCommands {
    /// Remove dependency cache entries this build can no longer use.
    Prune(CachePruneCli),
}

/// `CachePruneCli` — arguments for `alsem cache prune`.
#[derive(Parser)]
struct CachePruneCli {
    /// Override the dependency cache directory (default ~/.al-sem/cache/).
    #[arg(long = "dep-cache-dir")]
    dep_cache_dir: Option<String>,

    /// Report what would be removed without deleting anything.
    #[arg(long = "dry-run", default_value_t = false)]
    dry_run: bool,
}

/// `EventsCli` — top-level `events` subcommand group.
#[derive(Parser)]
struct EventsCli {
    #[command(subcommand)]
    command: EventsCommands,
}

#[derive(Subcommand)]
enum EventsCommands {
    /// Event fan-out report: publishers → subscriber counts + coverage.
    Fanout(EventsFanoutCli),
    /// Event chain report: transitive walk from each publisher root.
    Chains(EventsChainsCli),
    /// What runs when a table's record is inserted, modified, deleted, renamed
    /// or a field validated: table-event subscribers, table and table-extension
    /// triggers and global database triggers, per table, across every app whose
    /// source is loaded; "none-observed" names what was searched and what was not.
    Table(EventsTableCli),
    /// The event contract of the workspace's publishers: one row per (publisher,
    /// raise site) with the conditions around the raise and the parameters passed
    /// (var or not, and whether the caller tests a var after the call); a publisher
    /// no loaded code raises is listed as never raised.
    Contract(EventsContractCli),
}

/// `EventsContractCli` — arguments for `alsem events contract <ws>` (ENG-254).
#[derive(Parser)]
struct EventsContractCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// An event: its name or internal id. Repeatable; default: every workspace
    /// publisher.
    #[arg(long = "event")]
    event: Vec<String>,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Analyse the workspace alone. The default loads the dependency code it
    /// demands, so the dependency events the workspace raises are resolved and
    /// named in the summary. The exact rows are the same (dependency code cannot
    /// name a workspace publisher); it may add an interface-dispatch row from
    /// dependency code that dispatches into a workspace publisher.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// Accepted for symmetry with the other commands; the output has no
    /// timestamp or version.
    #[arg(long, default_value_t = false)]
    deterministic: bool,
}

/// `EventsTableCli` — arguments for `alsem events table <ws> --table T`.
#[derive(Parser)]
struct EventsTableCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// A table: number, name or internal id (`{app guid}/table/{n}`).
    /// Repeatable: one block per table, in order.
    #[arg(long = "table", required = true)]
    table: Vec<String>,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Analyse the workspace alone. The default loads its dependencies, so
    /// their tables, subscribers and triggers are searched too.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// Accepted for symmetry with the other commands; the output has no
    /// timestamp or version.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Internal: the global-trigger verdict census over every table (JSON).
    #[arg(long = "census", hide = true, default_value_t = false)]
    census: bool,

    /// The front end the answer is for (internal; the MCP server passes
    /// `mcp`). The report reads the same on every surface.
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,
}

/// `EventsFanoutCli` — arguments for `alsem events fanout <ws>`.
#[derive(Parser)]
struct EventsFanoutCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Scope: primary (default) | all.
    #[arg(long = "scope", default_value = "primary")]
    scope: String,

    /// Coverage policy: warn (default) | strict | ignore.
    #[arg(long = "coverage-policy", default_value = "warn")]
    coverage_policy: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Exit 1 if any analyzer error-severity diagnostic.
    #[arg(long, default_value_t = false)]
    strict: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so a dependency's events are seen, at more
    /// memory and time.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,
}

/// `EventsChainsCli` — arguments for `alsem events chains <ws>`.
#[derive(Parser)]
struct EventsChainsCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Scope: primary (default) | all.
    #[arg(long = "scope", default_value = "primary")]
    scope: String,

    /// Coverage policy: warn (default) | strict | ignore.
    #[arg(long = "coverage-policy", default_value = "warn")]
    coverage_policy: String,

    /// Maximum chain depth (0..256). Default 16.
    #[arg(long = "max-depth")]
    max_depth: Option<usize>,

    /// Maximum chain node budget. Default 1024.
    #[arg(long = "max-nodes")]
    max_nodes: Option<usize>,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Exit 1 if any analyzer error-severity diagnostic.
    #[arg(long, default_value_t = false)]
    strict: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so a dependency's events are seen, at more
    /// memory and time.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,
}

/// `DiffCli` — arguments for `alsem diff <old> <new>`.
#[derive(Parser)]
#[command(after_help = "Exit codes:
  0  no finding at or above --fail-on (or no --fail-on)
  1  a finding at or above --fail-on; also sides that can't be read or compared, a --renames file
     that can't be read, an error under --strict, incomplete coverage under --coverage-policy strict,
     or an unknown --format, --coverage-policy or --fail-on value
  2  a request diff can't answer, such as --fail-on high with --entry, --entry-kind or --raises,
     or an unknown flag: no diff was made")]
struct DiffCli {
    /// Old side: a snapshot file (.json/.cbor/.cbor.gz) or a workspace directory.
    old: String,

    /// New side: a snapshot file (.json/.cbor/.cbor.gz) or a workspace directory. Not a file an
    /// older alsem wrote: an effect that version did not know yet would count as lost.
    new: String,

    /// Output format: human | json | sarif. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Coverage policy: loose | strict. Strict drops findings under incomplete coverage.
    #[arg(long = "coverage-policy", default_value = "loose")]
    coverage_policy: String,

    /// Path to a rename-overlay JSON ({oldStableId: newStableId}).
    #[arg(long = "renames")]
    renames: Option<String>,

    /// Exit 1 if any finding is at/above this severity: critical|high|medium|low|info. The raise
    /// view (--entry, --entry-kind, --raises) reports `medium` at most and refuses the two above
    /// it (exit 2).
    #[arg(long = "fail-on")]
    fail_on: Option<String>,

    /// Exit 1 on any error-severity analyzer diagnostic (workspace mode).
    #[arg(long = "strict", default_value_t = false)]
    strict: bool,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// The raise view (ENG-253): which events this entry point can raise, old
    /// against new. A selector (as `query`/`explain` read it), or
    /// '<old selector>=<new selector>' for an entry point that moved or was
    /// renamed. Repeatable.
    #[arg(long = "entry")]
    entry: Vec<String>,

    /// The raise view over every workspace routine of this root kind
    /// (`rootClassifications`, either side). Repeatable.
    #[arg(long = "entry-kind")]
    entry_kind: Vec<String>,

    /// The raise view over every root-classified workspace routine.
    #[arg(long = "raises", default_value_t = false)]
    raises: bool,

    /// Build both workspace sides cross-app (the raise view only).
    #[arg(long = "cross-app", default_value_t = false)]
    cross_app: bool,

    /// With --cross-app: list dependency events too (they then count for
    /// --fail-on).
    #[arg(long = "all-events", default_value_t = false)]
    all_events: bool,
}

#[derive(Parser)]
#[command(after_help = "Exit codes:
  0  no finding at or above --fail-on (or no --fail-on)
  1  a finding at or above --fail-on
  2  the analysis failed, its report could not be written, or a flag is unknown
  3  a setting that can't work, such as an unknown check: no report, and no file was written
  4  --require-dependencies: some code or calls could not be read or resolved")]
struct AnalyzeCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Path to the .alpackages directory (reserved; source-only Stage 1).
    #[arg(long)]
    alpackages: Option<String>,

    /// Pin timestamps / version for byte-stable output (reserved; SARIF is already stable).
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Drop findings below this severity: critical|high|medium|low|info. Most detectors report at
    /// most `medium`.
    #[arg(long = "min-severity")]
    min_severity: Option<String>,

    /// Comma-separated allow-list of detector ids. Mutually exclusive with --preset.
    #[arg(long = "detector")]
    detector: Option<String>,

    /// Run a named detector bundle (e.g. transaction-integrity).
    #[arg(long = "preset")]
    preset: Option<String>,

    /// primary (default) drops findings anchored in a dependency; all keeps them.
    #[arg(long = "scope", default_value = "primary")]
    scope: String,

    /// Cap output at the first N findings (after filtering).
    #[arg(long = "limit")]
    limit: Option<usize>,

    /// Output format: sarif | pr-summary | terminal | json | html | auto.
    /// `auto` resolves to `terminal` when stdout is a TTY, else `json`.
    #[arg(long = "format", default_value = "auto")]
    format: String,

    /// Pin the SARIF driver.version (e.g. gate-sarif-v1) for byte-stable output.
    #[arg(long = "sarif-version-override")]
    sarif_version_override: Option<String>,

    /// Exit 1 if any kept finding is at/above this severity: critical|high|medium|low|info.
    /// Most detectors report at most `medium`, so `high` and `critical` are refused (exit 3) unless
    /// --detector or --preset names one that can report that level.
    #[arg(long = "fail-on")]
    fail_on: Option<String>,

    /// Make a degraded dependency-coverage preflight FAIL (exit 4).
    #[arg(long = "require-dependencies", default_value_t = false)]
    require_dependencies: bool,

    /// Path to a baseline file: findings whose fingerprint is listed are suppressed, unless
    /// they now rank higher or reach a database operation that was not accepted.
    #[arg(long = "baseline")]
    baseline: Option<String>,

    /// Update the --baseline file: add the current findings, drop only the entries this run
    /// proves fixed (it keeps what its filters did not look at), then apply it.
    #[arg(long = "update-baseline", default_value_t = false)]
    update_baseline: bool,

    /// Group terminal output by: object | routine | table | detector | file.
    /// Only acted on when the resolved format is `terminal`.
    #[arg(long = "group-by")]
    group_by: Option<String>,

    /// Opt-in: augment each finding in `--format json` with `evidencePath` (the call
    /// chain) and a POSITION-derived `enclosingMember`/`originatingObject` discriminator
    /// on its `primaryLocation`, and state `lineBase: 1` (every line 1-based). The
    /// document's `schemaVersion` is then `3.1.0`; without the flag it is `3.0.0`.
    #[arg(long = "with-evidence", default_value_t = false)]
    with_evidence: bool,

    /// Analyse the workspace alone. The default analyses it with the dependencies it
    /// requires (their code the workspace reaches, and around the dependency events it
    /// subscribes to), which finds more, at more memory and time.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// Show only these concerns' findings: performance | behaviour (or behavior) |
    /// maintainability, comma-separated. The rest is hidden after --scope and before
    /// --limit, the baseline and suppressions, and every format says how many were
    /// hidden per detector. A focused SARIF file is a PARTIAL report: do not upload
    /// it as the full scan (consumers read a missing alert as fixed). Refused with
    /// --update-baseline and --fail-on.
    #[arg(long = "focus")]
    focus: Option<String>,
}

/// `ProveCli` — arguments for `alsem prove <ws> <routine> <question>`.
#[derive(Parser)]
struct ProveCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Routine selector: display name or StableRoutineId.
    routine: String,

    /// Prove question. About the routine's existing effects (what it and its
    ///   callees already do): may-commit | commits-on-success-path |
    ///   writes-table:<name> | publishes-event:<name> | reaches-ui |
    ///   throws-error. `reaches-ui` is interactive UI (Message, Confirm,
    ///   StrMenu, Page/Report Run or RunModal, Hyperlink,
    ///   UploadIntoStream/DownloadFromStream/Upload/Download, a Dialog's
    ///   Open/Update); an Error is `throws-error`'s. About its callers'
    ///   context (before adding a COMMIT, an error or UI to it):
    ///   callers-have-pending-writes | callers-intercept-errors |
    ///   callers-may-run-noninteractive. For these, a codeunit or report number
    ///   handed to an app that is loaded without source isn't followed.
    ///
    /// A `no` is about the loaded apps only (README, "What a `no` covers").
    question: String,

    /// Output format: json | human. Defaults to json.
    #[arg(long = "format", default_value = "json")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so effects on a dependency's tables resolve,
    /// at more memory and time.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Assume the loaded world is all there is (G24): an interface call
    /// dispatches only to the implementations loaded, which the cone already
    /// follows, so its open-world row stops blocking. A site with an
    /// implementer that could not be resolved still blocks. A result that
    /// relies on it carries `assumptions: ["closed-world"]`, and its
    /// obligations count the waived rows in `closedWorldRows`.
    ///
    /// Without it, prove assumes only that no event subscriber exists beyond
    /// the loaded ones (which includes the loggers behind System Application's
    /// `Telemetry Logger`, registered by subscribers). An answer that holds
    /// only under that carries `assumptions: ["loaded-subscribers"]`, and
    /// `"page-user-actions-not-followed"` too when the code opens a page: what
    /// a user then does on the page is not followed. A `no` with
    /// `"global-triggers-not-followed"` leaves out what a stored write runs
    /// through a global trigger (`OnDatabaseInsert`, ...), such as the change
    /// log: look in Change Log Setup whether the table is logged there. For
    /// `commit-between` that write may stand anywhere in the routine or in what
    /// it calls. Where such a trigger certainly runs, the answer is `unknown`
    /// (for `commit-between`: where it runs between A and B).
    #[arg(long = "closed-world", default_value_t = false)]
    closed_world: bool,

    /// Callers' context questions: assume no app outside the program depends
    /// on the workspace, so its public, protected and friend-visible
    /// procedures have no callers beyond the loaded ones, and no app outside
    /// opens a page. Without it such a caller blocks a `no`. It removes that
    /// one reason only: an answer that is unknown for another reason too, such
    /// as page code whose errors `alsem` does not judge yet, stays
    /// unknown. Its own flag, not `--closed-world`; a result
    /// that relies on it carries `assumptions: ["assume-no-dependents"]`.
    #[arg(long = "no-dependents", default_value_t = false)]
    no_dependents: bool,

    /// Human output: list every blocker. The default groups the blockers by
    /// kind with their counts and the first few of each, workspace ones
    /// first. The JSON always lists every one.
    #[arg(long, default_value_t = false)]
    detail: bool,

    /// throws-error only: keep the error sites whose static message text
    /// (a literal, a Label's or TextConst's value, `%1` placeholders kept) or
    /// Label/TextConst name contains TEXT, case-insensitive. A site whose
    /// message is not static (a variable or expression, an ErrorInfo, the
    /// platform's own) never matches it, and it blocks a `no`; an implicit
    /// error (TestField, an unguarded Get, …) matches only by its kind word.
    #[arg(long = "match", value_name = "TEXT")]
    match_text: Option<String>,

    /// Keep only the sites at FILE:LINE (a source path or its tail, a
    /// 1-based line): throws-error, writes-table:<table>, may-commit,
    /// reaches-ui.
    #[arg(long, value_name = "FILE:LINE")]
    site: Option<String>,

    /// throws-error or writes-table:<table>: keep only the sites of this
    /// operation (Error, TestField, FieldError, Get, …; Insert, Modify,
    /// ModifyAll, Delete, DeleteAll, Rename).
    #[arg(long, value_name = "KIND")]
    op: Option<String>,

    /// throws-error only: keep only the errors a record operation on this
    /// table raises (TestField, FieldError, an unguarded Get, …). A name or
    /// a number, as for writes-table; a table no loaded app has is an error.
    #[arg(long, value_name = "TABLE")]
    table: Option<String>,

    /// commit-between only: site A, FILE:LINE[:COL] (a source path or its
    /// tail, a 1-based line, an optional 1-based column; a call or record
    /// operation). The question: can a COMMIT that ends the caller's
    /// transaction run after A returns and before the next run of B? A `yes`
    /// means in some run, not in every run.
    /// Code that al-sem knows it can't read or follow and that may run A or B
    /// gives `unknown`, or a `no` that names its assumption, wherever the
    /// routine calls it.
    #[arg(long, value_name = "FILE:LINE[:COL]")]
    after: Option<String>,

    /// commit-between only: site B, FILE:LINE[:COL].
    #[arg(long, value_name = "FILE:LINE[:COL]")]
    before: Option<String>,

    /// With --match, --site, --op or --table: up to N distinct routes per
    /// matching site (1 to 10; default 1, one route), fewest hops first, each
    /// with its guards. A route is a simple path over (routine, known
    /// argument values) states, so recursion is followed only while it
    /// changes the known values; the answer says whether the enumeration
    /// completed (then every route is listed) or which cap fired (the routes
    /// asked, or 50,000 candidate edges per site), and how many candidate
    /// edges it examined and rejected.
    #[arg(long, value_name = "N")]
    routes: Option<usize>,
}

/// `ExplainCli` — arguments for `alsem explain <ws>` (intent-evidence spec
/// §4.4). Exactly one of `--routine`, `--diff`, or `--table` with `--field`.
#[derive(Parser)]
struct ExplainCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// A routine: display name, `<owner>::<routine>` or stable id (as `prove`
    /// reads it). Repeatable: one tree serves every routine, one card per
    /// routine found (sorted, each once: a selector given twice, or two naming
    /// one routine, give one card), a diagnostic per selector that names none
    /// or several. Exit 0 when any card, 2 when none. One selector writes the
    /// single-routine document; two or more write `"selectors": [..]` in its
    /// place.
    #[arg(long = "routine")]
    routine: Vec<String>,

    /// A unified diff (a file, or `-` for stdin): one card per routine it
    /// changes, the routines `digest --diff` resolves. An absolute path below
    /// the workspace names that file.
    #[arg(long = "diff")]
    diff: Option<String>,

    /// The folder the diff's paths are relative to (as `digest --diff-root`).
    /// An absolute path below the workspace names that file under any root.
    #[arg(long = "diff-root")]
    diff_root: Option<String>,

    /// With `--field`: a table name, number or id (as `query touches`).
    #[arg(long = "table")]
    table: Option<String>,

    /// With `--table`: a field name or number. One card per workspace routine
    /// that writes it (assignment, `Validate`, `ModifyAll`).
    #[arg(long = "field")]
    field: Option<String>,

    /// Write the majority rules as `al-sem.policy.yaml` pins (policy version
    /// 2) instead of cards: of `--table/--field` (with the rules below the
    /// bar commented out), or, alone, of every field the workspace writes.
    #[arg(long = "emit-policy", default_value_t = false)]
    emit_policy: bool,

    /// Output format: human | json. Defaults to human.
    #[arg(long = "format", default_value = "human")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), at more memory and time.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Every list complete, no fold: every table, entry point, page action,
    /// dependency gap and event-group name; up to 3 paths per item.
    #[arg(long = "detail", default_value_t = false)]
    detail: bool,

    /// Paths per item (default 1; 3 with --detail; at most 3; 0: none).
    #[arg(long = "max-paths")]
    max_paths: Option<usize>,

    /// Human output: the cited source line ±2 under each location (the text
    /// `aldump --dump-dependency-source` writes for a dependency).
    #[arg(long = "show-source", default_value_t = false)]
    show_source: bool,

    /// With `--routine`: answer "does it write table T?" for each card, by
    /// the evaluation `alsem prove <routine> writes-table:T` uses (the same
    /// answer, blockers and assumptions). May be repeated.
    #[arg(long = "writes-table", action = clap::ArgAction::Append)]
    writes_table: Vec<String>,

    /// Each card gains a "callers' context" section: the three callers'
    /// context answers (pending writes, intercepted errors, non-interactive
    /// entries) for an agent about to add a COMMIT, an error or UI. Only
    /// when asked: it walks the callers over the sited graph (built once;
    /// about a second on a large workspace) and runs the detectors. Not with
    /// --single-app.
    #[arg(long = "callers-context", default_value_t = false)]
    callers_context: bool,
}

/// `FingerprintCli` — arguments for `alsem fingerprint <ws>`.
#[derive(Parser)]
struct FingerprintCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Output format: human | json | cbor | cbor.gz. Default resolves to human
    /// (or json when --shard). `None` = not passed (distinguishes the default).
    #[arg(long = "format")]
    format: Option<String>,

    /// Write output to a file (single-file modes) or a directory (--shard).
    #[arg(long = "out")]
    out: Option<String>,

    /// Emit sharded JSON output (one file per app). Value: primary-only | all.
    #[arg(long = "shard")]
    shard: Option<String>,

    /// Witness reconstruction limit: false | 0 | <1..256> | all. Default: 3.
    /// `None` = not passed; `Some("3")` (explicit default) does NOT trigger the
    /// query branch (mirrors index.ts:439 `!== "3"`).
    #[arg(long = "witness")]
    witness: Option<String>,

    /// Root-kind filter (comma-separated RootKind list; human/json only).
    #[arg(long = "roots")]
    roots: Option<String>,

    /// Routine selector (display name or StableRoutineId). May be repeated.
    #[arg(long = "routine", action = clap::ArgAction::Append)]
    routine: Vec<String>,

    /// Direct facts only (default is inherited). Mirrors --no-include-inherited.
    #[arg(long = "no-include-inherited", default_value_t = false)]
    no_include_inherited: bool,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// Skip loading roots.config.json overlay even if present.
    #[arg(long = "no-roots-config", default_value_t = false)]
    no_roots_config: bool,

    /// Exit non-zero on any analyzer error-severity diagnostic.
    #[arg(long = "strict", default_value_t = false)]
    strict: bool,

    /// Human output verbosity: compact | full. Defaults to compact.
    #[arg(long = "verbosity", default_value = "compact")]
    verbosity: String,

    /// Emit the lean routine-inventory projection (apps + identities + per-routine
    /// inventory + coverage + rootClassifications). Omits the heavy consumed-core
    /// keys. Implies --format=json; incompatible with --shard and binary formats.
    #[arg(long = "inventory-only", default_value_t = false)]
    inventory_only: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so effects on a dependency's tables resolve,
    /// at more memory and time. Applies to `--routine` and `--inventory-only`; the
    /// other forms analyse the workspace alone in this release.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,
}

/// `DigestCli` — arguments for `alsem digest <ws>`.
#[derive(Parser)]
struct DigestCli {
    /// Path to the AL workspace root.
    workspace: String,

    /// Source file(s) to treat as changed: a path relative to the workspace or
    /// to the git top level, or a `ws:` id naming one workspace file exactly.
    /// With --diff-root, a path is read relative to that folder only. An
    /// absolute path below the workspace names that file. May be repeated.
    /// Mutually exclusive with --order (rejected).
    #[arg(long = "file", action = clap::ArgAction::Append)]
    file: Vec<String>,

    /// Routine stable IDs or display names to treat as changed roots.
    #[arg(long = "routine", action = clap::ArgAction::Append)]
    routine: Vec<String>,

    /// Read a unified diff from a file (or `-` for stdin) to resolve changed roots.
    /// An absolute path below the workspace names that file.
    #[arg(long = "diff")]
    diff: Option<String>,

    /// Convenience alias — auto-detect: comma-list with `.al` entries → read like
    /// --file paths; else an existing file path → --diff; else → --changed-routines.
    /// A diff file named `*.al` needs --diff. An absolute path below the
    /// workspace names that file.
    #[arg(long = "changed")]
    changed: Option<String>,

    /// The folder the diff's and the file inputs' paths are relative to (a
    /// relative path resolves against the current directory; a `ws:` id still
    /// names its workspace file). The workspace must be inside it, as spelled
    /// or after resolving symlinks. Default: the nearest enclosing git top
    /// level (a `.git` folder or file at or above the workspace), where a path
    /// may also be workspace-relative; a path naming a workspace file both
    /// ways is reported `diff-file-ambiguous` (a diff path) or `file-ambiguous`
    /// (a file input) and gives no roots. With no enclosing repository, paths
    /// are workspace-relative. Folder names compare exactly, case included, on
    /// every platform. Under every root, an absolute path below the workspace
    /// (as spelled or its real path) names that file.
    #[arg(long = "diff-root")]
    diff_root: Option<String>,

    /// Paths per effect in the JSON document and the human output (default 1
    /// on a decision effect; 3 with --detail; at most 3; 0: none, counts only).
    #[arg(long = "max-paths")]
    max_paths: Option<usize>,

    /// Unfolded 3.x document: every path kept (up to 3), every scoped
    /// guarantee, diagnostic, unresolved call site and per-resource group
    /// witness; the human output lists every name.
    #[arg(long = "detail", default_value_t = false)]
    detail: bool,

    /// JSON without indentation. Round-2 G35: the default of the 5.x
    /// document; `--compact=false` writes it indented. Older schemas
    /// (`--schema 4|3|2`) stay indented unless `--compact` is given.
    #[arg(long = "compact", num_args = 0..=1, default_missing_value = "true")]
    compact: Option<bool>,

    /// Answer "does it write table T?" for each root, by the evaluation
    /// `alsem prove <routine> writes-table:T` uses (the same answer, blockers
    /// and assumptions): `entries[].tableAnswers`. May be repeated. Not with
    /// --schema 2.
    #[arg(long = "writes-table", action = clap::ArgAction::Append)]
    writes_table: Vec<String>,

    /// `2`: the 2.x JSON document (the old shape over the current analysis),
    /// kept for one release window after wave 2 (removed at the latest of one
    /// full release, bc-dev-mcp's pin moving past 2.x, and 90 days; the date
    /// goes into the CHANGELOG at release preparation). Not with --detail,
    /// --max-paths or --compact. `3`: the 3.x document (every root's effects,
    /// crossings and paths in full), kept for one release after 4.0.0. `4`:
    /// the 4.3.0 document, kept for one release after 5.0.0. The default is
    /// 5.2.0 (`5`).
    #[arg(long = "schema")]
    schema: Option<u32>,

    /// Output format: json | human. Defaults to json.
    #[arg(long = "format", default_value = "json")]
    format: String,

    /// Write output to a file instead of stdout.
    #[arg(long = "out")]
    out: Option<String>,

    /// Pin timestamps / version for byte-stable output.
    #[arg(long, default_value_t = false)]
    deterministic: bool,

    /// NOT SUPPORTED: the digest command does not support ordering output.
    #[arg(long, default_value_t = false, hide = true)]
    order: bool,

    /// Analyse the workspace alone. The default loads the dependencies it requires
    /// (as `analyze` and `graph` do), so effects on a dependency's tables resolve,
    /// at more memory and time.
    #[arg(long = "single-app", default_value_t = false)]
    single_app: bool,

    /// The front end the answer is for (internal; the MCP server passes `mcp`).
    #[arg(long = "surface", hide = true, default_value = "cli", value_parser = parse_surface)]
    surface: Surface,

    /// Add a testCoverage block: which changed routines a [Test] procedure of
    /// the workspace app reaches. Sibling test apps are named, not loaded:
    /// `alsem tests` selects from them.
    #[arg(long, default_value_t = false)]
    tests: bool,

    /// Add DB_READ effects: one per table read site (Get, Find*, IsEmpty,
    /// Count*, Next, CalcFields, CalcSums), with the same coverage, witness and
    /// dependency-boundary rules as writes, and `payload.includeReads: true`.
    /// Limits: per read SITE, not per table (physical and temporary reads of a
    /// table are separate effects); an unresolved table has no resourceId; a
    /// dependency-boundary group has no resourceId or tempState and names at
    /// most 10 tables; LockTable is not a read; CalcFields reads only the
    /// record's own table, not FlowField sources; DB_READ is NOT ordering-graded,
    /// so its guarantees are always empty ("not graded", not "no label applies").
    #[arg(long = "include-reads", default_value_t = false)]
    include_reads: bool,

    /// Whether the `--changed` value exists as a path, decided once by the
    /// caller before planning ([`pin_changed`]; a batch's parent, and its
    /// worker gets the decision). Planning never asks the file system. A value
    /// with a `.al` entry is file inputs whatever this says (#362).
    #[arg(skip)]
    changed_is_file: Option<bool>,
}

fn main() -> ExitCode {
    // FIRST statement: mimalloc reads an option lazily and then caches it, and
    // the first purge cannot happen before the process has allocated its way
    // through argument parsing. See `MI_OPTION_PURGE_DELAY`'s doc for why 0 is
    // load-bearing (without it this allocator REGRESSES peak RSS on a small
    // workspace) and how the index is pinned.
    //
    // SAFETY: an FFI call into mimalloc's own option table. It is
    // thread-safe by contract, and this runs before the process starts any
    // thread of its own.
    unsafe { libmimalloc_sys::mi_option_set(MI_OPTION_PURGE_DELAY, 0) };
    // TLS-22: the literal pass's worker count, for measurement only; the
    // library never reads the environment for it.
    if let Some(n) = std::env::var("AL_SEM_REACH_WORKERS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        al_sem::engine::l5::digest_cli::set_default_reach_workers(n);
    }
    // TLS-21, measurement only: a traced one-shot up walk measures its own
    // memory window (it resets the process's peak mark).
    if std::env::var("AL_SEM_UP_WALK_WINDOW").as_deref() == Ok("1") {
        al_sem::engine::l5::digest_cli::set_up_walk_window();
    }
    // The process span; its drop emits `peak.process_mb` / `peak.post_attach_mb`
    // (#160 §4.1.4). Declared before `code`, so it drops after the census report.
    // A batch opens its trace file only after its write check (TLS-109).
    if std::env::args_os().nth(1).is_some_and(|a| a == "batch") {
        al_sem::engine::perf_trace::defer_file();
    }
    let _run = al_sem::engine::perf_trace::run("alsem");
    // ENG-110: the dependency IR cache, for the whole body (its drop writes the report's end
    // line); `engine-host` returns through here too, and so does a batch run, which uses it in
    // the parent and every worker (TLS-116). On Windows the image key is made here (TLS-117).
    let _ir = al_sem::program::ir_cache::install_from_env();
    // Warnings go to stderr (a dropped dependency was once only a `warn!` that
    // nothing printed); `RUST_LOG` overrides the level. stdout is unchanged.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let cli = Cli::parse();
    let code = match cli.command {
        Commands::Batch(b) => run_batch_cmd(b),
        Commands::EngineHost(h) => engine::run_engine_host(h),
        Commands::EngineAsk(a) => engine::run_engine_ask(a),
        Commands::Mcp(m) => engine::run_mcp(m),
        Commands::Policy(PolicyCli {
            command: PolicyCommands::Explain(e),
        }) => run_policy_explain_cmd(e),
        Commands::Cache(CacheCli {
            command: CacheCommands::Prune(p),
        }) => run_cache_prune_cmd(p),
        Commands::Tests(t) if t.part.is_none() => run_tests_cmd(t),
        Commands::Impact(t) if t.part.is_none() => run_impact_cmd(t),
        job => {
            // The process's one request (context-server design r3 §4.3): the
            // argv decoded, the request's file-system questions decided here
            // (real stdin, the file system now), then planned.
            let cx = PlanCx::new(&PlanReads::process());
            let (job, cx) = decide(job, cx, None);
            run_planned(plan(job, false, &cx), &cx)
        }
    };
    // The process-cumulative cone census, once, after every cone the command
    // composed (#160 §4.1.7). One OnceLock read when off.
    al_sem::engine::l5::detector_context::report_cones_census();
    code
}

// ── output (#160 spec §4.2.5, #277 D1/D2.3) ──────────────────────────────────
//
// A command through the batch driver: standalone is a batch of one, and its
// writes replay in its standalone order (`al_sem::engine::batch::output`,
// which holds the one write-failure rule). The commands with no view
// (`policy explain`, `cache prune`) write through `write_actions`, the same
// replay.

/// A command parsed and validated, before its workspace is read (#277 D3):
/// its validation failure (a job with no view), or what it reads and how its
/// job is made off those reads.
enum Planned {
    Failed(Failed),
    Ready {
        /// Each workspace it reads, with what it reads of it.
        reads: Vec<(PathBuf, WorkspaceNeeds)>,
        /// Read the workspaces through the shared reader and make the job
        /// (it borrows what `make` holds in its slot).
        make: Box<MakeJob>,
    },
}

impl Planned {
    /// Each workspace it reads, with what it reads of it.
    fn reads(&self) -> Vec<(PathBuf, WorkspaceNeeds)> {
        match self {
            Planned::Ready { reads, .. } => reads.clone(),
            Planned::Failed(_) => vec![],
        }
    }
}

/// What a job borrows, owned by the batch, one slot per job: the jobs are
/// made in a loop, never one call deeper per job (#277 final r1 FR-12).
type Slot = std::cell::OnceCell<Box<dyn std::any::Any>>;

/// Makes a command's job off the shared reads, borrowing its slot.
type MakeJob = dyn for<'s> FnOnce(&'s WorkspaceReader, &'s Slot) -> Box<dyn Job + 's>;

/// `value` held in `slot` for as long as the batch's jobs live.
fn hold<T: 'static>(slot: &Slot, value: T) -> &T {
    assert!(slot.set(Box::new(value)).is_ok(), "one value per slot");
    slot.get()
        .and_then(|v| v.downcast_ref())
        .expect("the value just held")
}

/// Every planned job made, in order, each off its own slot; then the reader
/// gives its reads up to the jobs (#277 final r2 R2-5).
fn make_jobs<'s>(
    planned: Vec<Planned>,
    reader: &'s WorkspaceReader,
    slots: &'s [Slot],
) -> Vec<Box<dyn Job + 's>> {
    let jobs = planned
        .into_iter()
        .zip(slots)
        .map(|(p, slot)| match p {
            Planned::Failed(f) => Box::new(f) as Box<dyn Job>,
            Planned::Ready { make, .. } => make(reader, slot),
        })
        .collect();
    reader.made();
    jobs
}

/// A command that reads `workspace` with `needs` (stated once, #277 R7-5):
/// `make` gets that read, which its job hands to the driver (R7-1), so no
/// job keeps a workspace read alive past its views.
fn ready(
    workspace: &str,
    needs: WorkspaceNeeds,
    make: impl for<'s> FnOnce(&'s Slot, HandOff) -> Box<dyn Job + 's> + 'static,
) -> Planned {
    let path = PathBuf::from(workspace);
    Planned::Ready {
        reads: vec![(path.clone(), needs)],
        make: Box::new(move |reader, slot| make(slot, HandOff::new(reader.read(&path, needs)))),
    }
}

/// What digest, prove and fingerprint read: the snapshot's input rows.
const FINGERPRINT_ROWS: WorkspaceNeeds = WorkspaceNeeds {
    build_only: false,
    fingerprint_rows: true,
};

/// The reader a request's jobs read their workspaces through: the run's own
/// reads, holding the request's given workspace read ([`PlanCx::inputs`]) when
/// it has one, so its job reads no workspace itself.
fn reader_for(reads: Vec<(PathBuf, WorkspaceNeeds)>, cx: &PlanCx) -> WorkspaceReader {
    let reader = WorkspaceReader::new(reads);
    if let Some(inputs) = &cx.inputs {
        reader.give(Arc::clone(inputs));
    }
    reader
}

/// Run a command as a batch of one (#277 D1).
fn run_planned(planned: Planned, cx: &PlanCx) -> ExitCode {
    let reader = reader_for(planned.reads(), cx);
    let slots = [Slot::new()];
    let jobs = make_jobs(vec![planned], &reader, &slots);
    ExitCode::from(run_standalone(&*jobs[0]))
}

/// A job that failed its own validation: `line` on stderr, exit `exit`; a
/// failed stderr write exits `write_failure_exit` (analyze 2, else 1).
fn failed(line: impl Into<String>, exit: u8, write_failure_exit: u8) -> Planned {
    Planned::Failed(Failed {
        output: JobOutput::lines(&[line.into()], exit),
        write_failure_exit,
    })
}

/// A parsed command as a planned job. `batch`, `policy explain` and `cache
/// prune` are no jobs: `main` runs them, and a manifest refuses them first.
/// `in_batch`: a manifest job, whose `--format auto` is JSON (A12.3). `cx`:
/// the request's planning context, the only way planning reads stdin or a
/// file ([`PlanCx`]); its file-system questions were decided by the caller
/// ([`decide`]), so planning probes nothing (`make_job` of context-server
/// design r3 §4.3). A request given a workspace read ([`PlanCx::inputs`]) may
/// read only that workspace, with no more than the read holds: anything else
/// is refused (exit 3) before a job is made.
fn plan(command: Commands, in_batch: bool, cx: &PlanCx) -> Planned {
    let planned = plan_command(command, in_batch, cx);
    if let Some(inputs) = &cx.inputs {
        let given = cx.absolute(&inputs.workspace).ok();
        for (path, needs) in planned.reads() {
            if cx.absolute(&path).ok() != given || !inputs.holds(needs) {
                return failed(
                    format!(
                        "al-sem: workspace '{}' is not the workspace this request reads ('{}')",
                        path.display(),
                        inputs.workspace.display()
                    ),
                    exit::CONFIG_ERROR,
                    1,
                );
            }
        }
    }
    planned
}

/// A batch parent's decisions for its worker's job: `--changed` names a diff
/// file, and the diff root.
type Shipped = (Option<bool>, Option<Result<PathRoot, String>>);

/// The decoded request's file-system questions, decided by its caller before
/// planning (context-server design r3 §4.3; review r2 #16): whether
/// `digest --changed` names a diff file ([`pin_changed`]) and the diff root
/// ([`decide_diff_root`]), each through `cx` (so its probes are this request's
/// touched reads), or as `shipped` when a batch's parent decided them for its
/// worker.
fn decide(mut command: Commands, mut cx: PlanCx, shipped: Option<Shipped>) -> (Commands, PlanCx) {
    match shipped {
        Some((changed, root)) => {
            pin_changed(&mut command, changed, &cx);
            cx.diff_root_decided = root;
        }
        None => {
            pin_changed(&mut command, None, &cx);
            cx.diff_root_decided = diff_root_of(&command, &cx);
        }
    }
    (command, cx)
}

fn plan_command(command: Commands, in_batch: bool, cx: &PlanCx) -> Planned {
    match command {
        Commands::Analyze(a) => plan_analyze(a, in_batch),
        Commands::Digest(d) => plan_digest(d, cx),
        Commands::Prove(p) => plan_prove(p),
        Commands::Explain(e) => plan_explain(e, cx),
        Commands::Fingerprint(f) => plan_fingerprint(f),
        Commands::Diff(d) => plan_diff(d),
        Commands::Events(e) => match e.command {
            EventsCommands::Fanout(f) => plan_events_fanout(f),
            EventsCommands::Chains(c) => plan_events_chains(c),
            EventsCommands::Table(t) => plan_events_table(t),
            EventsCommands::Contract(c) => plan_events_contract(c),
        },
        Commands::Policy(p) => match p.command {
            PolicyCommands::Check(c) => plan_policy_check(c, cx),
            PolicyCommands::Explain(_) => unreachable!("policy explain is no job"),
        },
        Commands::Query(q) => match q.command {
            QueryCommands::Touches(t) => plan_query_touches(t),
            QueryCommands::Effects(e) => plan_query_effects(e),
        },
        Commands::Graph(g) => plan_graph(g),
        Commands::Tests(t) => plan_tests(t, cx),
        Commands::Impact(t) => plan_impact(t, cx),
        Commands::Cache(_)
        | Commands::Batch(_)
        | Commands::EngineHost(_)
        | Commands::EngineAsk(_)
        | Commands::Mcp(_) => {
            unreachable!("no job")
        }
    }
}

// ── batch command (#277 D2) ──────────────────────────────────────────────────

/// The command a manifest job may not name, or `None` for a job command.
fn refused(command: &Commands) -> Option<&'static str> {
    match command {
        Commands::Batch(_) => Some("batch"),
        Commands::EngineHost(_) => Some("engine-host"),
        Commands::EngineAsk(_) => Some("engine-ask"),
        Commands::Mcp(_) => Some("mcp"),
        Commands::Cache(_) => Some("cache prune"),
        // `tests` runs several parts (one per universe); a part is a job.
        Commands::Tests(t) if t.part.is_none() => Some("tests"),
        Commands::Impact(t) if t.part.is_none() => Some("impact"),
        Commands::Policy(PolicyCli {
            command: PolicyCommands::Explain(_),
        }) => Some("policy explain"),
        _ => None,
    }
}

/// One manifest job's command, or the reason it cannot run: clap's first
/// line, or a refused command.
fn parse_job(argv: &[String]) -> Result<Commands, String> {
    let cli = Cli::try_parse_from(std::iter::once("alsem").chain(argv.iter().map(String::as_str)))
        .map_err(|e| {
            // clap's `error:` line; a help or version request has none.
            let text = e.to_string();
            let line = text.lines().find(|l| l.starts_with("error:"));
            match (argv.is_empty(), line) {
                (true, _) => "no command".to_string(),
                (false, Some(line)) => line.to_string(),
                (false, None) => format!("not a command: {}", argv.join(" ")),
            }
        })?;
    match refused(&cli.command) {
        Some(name) => Err(format!("'{name}' cannot run in a batch")),
        None => Ok(cli.command),
    }
}

/// What a job that failed its own validation writes (D2.4): its two streams,
/// nothing its command line names (#277 final r1 FR-2).
fn stream_paths(streams: &JobStreams) -> JobPaths {
    use al_sem::engine::batch::manifest::Target;
    JobPaths {
        writes: vec![
            Target::File(streams.stdout.clone()),
            Target::File(streams.stderr.clone()),
        ],
        ..JobPaths::default()
    }
}

/// What a test scope read takes (TLS-109): the workspace's `.al-sem.json`
/// and every app folder the discovery reads, accepted or not, discovered now
/// as the job will (a relative `--test-app` against the cwd, as the job
/// takes it: [`absolute_test_apps`]).
fn test_scope_reads(workspace: &str, test_app: &[String], p: &mut JobPaths) {
    use al_sem::engine::test_select::scope::{ScopeRequest, discover};
    use std::collections::HashMap;
    use std::sync::Mutex;
    /// One discovery per (workspace, test apps) of the run: it walks folders
    /// and asks git, and a manifest repeats the same scope across jobs.
    type Found = (Vec<PathBuf>, Vec<PathBuf>);
    type Discovered = HashMap<(String, Vec<String>), Found>;
    static FOUND: Mutex<Option<Discovered>> = Mutex::new(None);
    let ws = Path::new(workspace);
    p.reads
        .push(al_sem::state_paths::workspace_config_for_read(ws));
    let key = (workspace.to_string(), test_app.to_vec());
    let (folders, ignore_files) = FOUND
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .entry(key)
        .or_insert_with(|| {
            let req = ScopeRequest {
                test_apps: absolute_test_apps(test_app),
            };
            let scope = discover(ws, &req);
            (scope.read, scope.ignore_files)
        })
        .clone();
    p.workspaces.extend(folders);
    // The git ignore rules it consulted are read too.
    p.reads.extend(ignore_files);
}

/// The `--test-app` folders as a test job names them to its scope: each
/// against the cwd (`None`: none named).
fn absolute_test_apps(test_app: &[String]) -> Option<Vec<PathBuf>> {
    (!test_app.is_empty()).then(|| {
        test_app
            .iter()
            .map(|a| {
                let p = PathBuf::from(a);
                if p.is_absolute() {
                    p
                } else {
                    std::path::absolute(&p).unwrap_or(p)
                }
            })
            .collect()
    })
}

/// What a manifest job writes and reads (#277 D2.4): its two streams, then
/// what its command line names.
fn job_paths(command: &Commands, streams: &JobStreams) -> JobPaths {
    use al_sem::engine::batch::manifest::Target;
    let mut p = stream_paths(streams);
    let file = |s: &String| Target::File(PathBuf::from(s));
    let (workspace, out): (Option<&String>, Option<&String>) = match command {
        Commands::Analyze(a) => {
            // An update reads the old file too: it merges into it (TLS-106).
            if let Some(b) = &a.baseline {
                if a.update_baseline {
                    p.writes.push(file(b));
                    p.update = Some(PathBuf::from(b));
                }
                p.reads.push(PathBuf::from(b));
            }
            (Some(&a.workspace), None)
        }
        Commands::Digest(d) => {
            let changed = d.changed.as_deref().map(|v| detect_changed(d, v));
            let changed_diff = match &changed {
                Some(ChangedAutoDetect::Diff(f)) => Some(f),
                _ => None,
            };
            for diff in d.diff.iter().chain(changed_diff).filter(|f| *f != "-") {
                p.reads.push(PathBuf::from(diff));
            }
            (Some(&d.workspace), d.out.as_ref())
        }
        Commands::Prove(c) => (Some(&c.workspace), c.out.as_ref()),
        Commands::Explain(e) => {
            p.reads
                .extend(e.diff.iter().filter(|f| *f != "-").map(PathBuf::from));
            (Some(&e.workspace), e.out.as_ref())
        }
        Commands::Fingerprint(f) if f.shard.is_some() => {
            p.writes
                .extend(f.out.as_deref().map(|o| Target::Dir(PathBuf::from(o))));
            (Some(&f.workspace), None)
        }
        Commands::Fingerprint(f) => (Some(&f.workspace), f.out.as_ref()),
        Commands::Diff(d) => {
            let workspaces = al_sem::engine::gate::diff::cli::diff_reads(&d.old, &d.new);
            for side in [&d.old, &d.new] {
                if !workspaces.iter().any(|(w, _)| w == Path::new(side)) {
                    p.reads.push(PathBuf::from(side));
                }
            }
            p.workspaces.extend(workspaces.into_iter().map(|(w, _)| w));
            p.reads.extend(d.renames.iter().map(PathBuf::from));
            (None, d.out.as_ref())
        }
        Commands::Events(e) => match &e.command {
            EventsCommands::Fanout(f) => (Some(&f.workspace), f.out.as_ref()),
            EventsCommands::Chains(c) => (Some(&c.workspace), c.out.as_ref()),
            EventsCommands::Table(t) => (Some(&t.workspace), t.out.as_ref()),
            EventsCommands::Contract(c) => (Some(&c.workspace), c.out.as_ref()),
        },
        Commands::Policy(PolicyCli {
            command: PolicyCommands::Check(c),
        }) => {
            p.reads.extend(c.policy.iter().map(PathBuf::from));
            (Some(&c.workspace), c.out.as_ref())
        }
        Commands::Query(q) => match &q.command {
            QueryCommands::Touches(t) => (Some(&t.workspace), t.out.as_ref()),
            QueryCommands::Effects(e) => (Some(&e.workspace), e.out.as_ref()),
        },
        Commands::Graph(g) => (Some(&g.workspace), g.out.as_ref()),
        Commands::Tests(t) => {
            if let Some(d) = t.diff.as_deref().filter(|d| *d != "-") {
                p.reads.push(PathBuf::from(d));
            }
            // `--part select` reads the production app as a source dependency.
            p.workspaces
                .extend(t.production_root.iter().map(PathBuf::from));
            if matches!(t.part.as_deref(), Some("roots" | "event-roots")) {
                test_scope_reads(&t.workspace, &t.test_app, &mut p);
            }
            (Some(&t.workspace), t.out.as_ref())
        }
        // `--from-json` reads its answer and nothing else (no workspace).
        Commands::Impact(t) if t.from_json.is_some() => {
            p.reads
                .extend(t.from_json.iter().filter(|s| *s != "-").map(PathBuf::from));
            (None, None)
        }
        Commands::Impact(t) => {
            if let Some(d) = t.diff.as_deref().filter(|d| *d != "-") {
                p.reads.push(PathBuf::from(d));
            }
            // `--part main` reads these folders' packages, its source
            // dependencies (relative to the workspace, as the loader takes
            // them) and the test scope.
            p.package_roots
                .extend(t.package_root.iter().map(PathBuf::from));
            let ws = Path::new(t.ws());
            p.workspaces.extend(t.source_dep.iter().map(|s| ws.join(s)));
            if t.part.as_deref() == Some("main") {
                test_scope_reads(t.ws(), &t.test_app, &mut p);
            }
            (t.workspace.as_ref(), t.out.as_ref())
        }
        Commands::Policy(_)
        | Commands::Cache(_)
        | Commands::Batch(_)
        | Commands::EngineHost(_)
        | Commands::EngineAsk(_)
        | Commands::Mcp(_) => (None, None),
    };
    p.workspaces.extend(workspace.map(PathBuf::from));
    p.writes.extend(out.map(file));
    p
}

/// A usage error of `alsem batch`: `line`, exit 3, nothing runs.
fn usage(line: String) -> ExitCode {
    ExitCode::from(replay(&JobOutput::lines(&[line], exit::CONFIG_ERROR), 1))
}

/// `alsem batch <manifest>`: the manifest is read once and every stream
/// directory checked (D2.1); every job's argv is parsed (a usage error runs
/// nothing, exit 3) and planned once, here: its validation, its `--changed`
/// decision and its stdin read (D3). Then every write target is checked
/// (D2.4), one batch runs in this process, two or more in `W` workers (D2.5,
/// D12), and the run prints one line per job in manifest order. Exit 0 when
/// every job ran, whatever its own exit; 1 when a worker died without its
/// lines (D2.2) or a write was refused at its claim (TLS-109). `--worker
/// <b>`: run the batch the parent writes on stdin.
///
/// Every file the run writes is claimed by its identity in a run-private
/// folder ([`claim`]), the workers' included. Each process spools its trace
/// in that folder; the parent publishes every spool at the end
/// ([`publish_traces`]).
fn run_batch_cmd(b: BatchCli) -> ExitCode {
    use al_sem::engine::perf_trace::{drop_file, spool_file};
    if let Some(w) = b.worker {
        // A worker writes only inside its parent's claims (TLS-109).
        let Some(dir) = std::env::var_os(claim::ENV) else {
            drop_file(Some("the worker has no claim folder"));
            return usage(format!(
                "al-sem batch: worker {w}: no claim folder ({}): a worker runs only under its parent",
                claim::ENV
            ));
        };
        claim::set_dir(dir.into());
        // The parent's cache snapshot, before any job (TLS-116): missing or
        // damaged, the worker runs nothing and fails the run.
        if let Some(dir) = claim::dir()
            && let Err(e) = al_sem::engine::batch::cache_guard::load(dir)
        {
            drop_file(Some("the worker has no cache snapshot"));
            eprintln!("al-sem batch: worker {w}: {e}");
            return ExitCode::from(claim::FAILED_EXIT);
        }
        // Its spool stays for the parent to publish, also if it dies.
        if let Some(spool) = claim::spool_path(&format!("w{w}"))
            && let Some(trace) = spool_file(&spool)
            && let Err(e) = claim::record_spool(&spool, &trace)
        {
            eprintln!(
                "perf_trace: {}: cannot record where to publish it ({e}); this worker's trace will not be published",
                trace.display()
            );
        }
        return run_worker(w);
    }
    let claims = match tempfile::tempdir() {
        Ok(d) => d,
        Err(e) => {
            drop_file(Some("the run has no claim folder"));
            return usage(format!(
                "al-sem batch: cannot make the run's claim folder: {e}"
            ));
        }
    };
    claim::set_dir(claims.path().to_path_buf());
    if let Some(spool) = claim::spool_path("parent") {
        spool_file(&spool);
    }
    let code = run_batch_parent(b);
    // The report's end line goes to the file registered in the claim folder,
    // so before that folder is removed (TLS-116).
    al_sem::program::ir_cache::report_end();
    // A run that ended before its write check passed opens no trace file.
    drop_file(Some("the batch ended before its write check passed"));
    code
}

/// [`run_batch_cmd`]'s parent run.
fn run_batch_parent(b: BatchCli) -> ExitCode {
    use al_sem::engine::batch::manifest::{check_stream_dirs, load};
    let manifest_path = Path::new(&b.manifest);
    let out_dir = b.out_dir.as_deref().map(Path::new);
    let manifest = match load(manifest_path, out_dir) {
        Ok(m) => m,
        Err(line) => return usage(line),
    };
    if let Err(line) = check_stream_dirs(&manifest, out_dir) {
        return usage(line);
    }
    // The run's shared reads: one stdin read for every `--diff -` job, each
    // file read once (D3), handed to the workers below. Each job is its own
    // request ([`PlanCx`]) over them.
    let reads = PlanReads::process();
    let mut parsed = Vec::new();
    for (bi, batch) in manifest.batches.iter().enumerate() {
        let mut commands = Vec::new();
        for (i, job) in batch.jobs.iter().enumerate() {
            match parse_job(&job.argv) {
                Ok(mut c) => {
                    pin_changed(&mut c, None, &PlanCx::new(&reads));
                    commands.push(c);
                }
                Err(why) => return usage(format!("al-sem batch: batch {bi} job {i}: {why}")),
            }
        }
        parsed.push(commands);
    }
    // What a job writes and reads, and its kind, follow its own validation:
    // a failed job writes only its streams and builds nothing (FR-2, FR-14),
    // but keeps its reads, so no other job writes a file it read (R2-1): its
    // command line's and every file its planning read or probed (F1).
    let (mut paths, mut kinds, mut planned, mut changed) = (vec![], vec![], vec![], vec![]);
    for (bi, (batch, commands)) in manifest.batches.iter().zip(parsed).enumerate() {
        let (mut plans, mut decided) = (Vec::new(), Vec::new());
        for (i, (job, command)) in batch.jobs.iter().zip(commands).enumerate() {
            let (kind, mut written) = (job_kind(&command), job_paths(&command, &job.streams));
            // The job's own request: its diff-root probes (the `.git` checks)
            // and its plan's reads join this job's reads.
            let mut cx = PlanCx::new(&reads);
            cx.diff_root_decided = diff_root_of(&command, &cx);
            decided.push((changed_is_file(&command), cx.diff_root_decided.clone()));
            let p = plan(command, true, &cx);
            written.reads.append(&mut cx.take_touched());
            let written = match p {
                // A refused job writes no file its command names, and its own
                // streams may not write one either (ENG-168): a refused
                // `--update-baseline B` with stdout B would empty B. Nor may
                // any write land under a directory it names (TLS-110).
                // `job_paths` lists the two streams first, then the named targets.
                Planned::Failed(_) => JobPaths {
                    reads: written.reads,
                    kept: written.writes.into_iter().skip(2).collect(),
                    ..stream_paths(&job.streams)
                },
                Planned::Ready { .. } => written,
            };
            paths.push((format!("batch {bi} job {i}"), written));
            kinds.extend(kind.filter(|_| !p.reads().is_empty()));
            plans.push(p);
        }
        planned.push(plans);
        changed.push(decided);
    }
    // The run reads its manifest: no job may write it (FR-3). Every process
    // of the run appends to the IR cache's report (TLS-116): a write of the run.
    let report = al_sem::program::ir_cache::report_path();
    paths.push((
        "the run".to_string(),
        JobPaths {
            reads: vec![manifest_path.to_path_buf()],
            writes: report
                .map(|r| al_sem::engine::batch::manifest::Target::File(r.to_path_buf()))
                .into_iter()
                .collect(),
            ..JobPaths::default()
        },
    ));
    let cwd = std::env::current_dir().unwrap_or_default();
    if let Err(line) = check_write_sets(&paths, &cwd) {
        al_sem::engine::perf_trace::drop_file(None);
        return usage(line);
    }
    if let Some(r) = report
        && let Err(e) = claim::register_shared(r, al_sem::program::ir_cache::REPORT_TAG)
    {
        al_sem::engine::perf_trace::drop_file(None);
        return usage(format!(
            "al-sem batch: the IR cache report {}: {e}",
            r.display()
        ));
    }
    // `ALSEM_TRACE_EXIT_AFTER` ends the process early: it publishes the
    // traces first, as the end below does (only once the check has passed).
    al_sem::engine::perf_trace::set_exit_hook(publish_traces);
    #[cfg(debug_assertions)]
    claim::test_seam_after_preflight();
    let w = admit(&kinds, manifest.batches.len());
    #[cfg(debug_assertions)]
    let w = al_sem::engine::batch::worker::test_seam_workers(w);
    if let ([batch], Some(plans)) = (&manifest.batches[..], planned.pop()) {
        let streams: Vec<JobStreams> = batch.jobs.iter().map(|j| j.streams.clone()).collect();
        let lines = run_one_batch(0, &streams, plans);
        report_peak(0);
        publish_traces();
        return print_lines(&lines);
    }
    drop(planned);
    // The workers get the parent's one stdin read, if a job made it (D3).
    let (stdin, files) = (reads.stdin_read(), reads.files());
    let batches: Vec<WorkerBatch> = manifest
        .batches
        .iter()
        .zip(&changed)
        .map(|(batch, decided)| {
            let input = WorkerInput {
                jobs: batch
                    .jobs
                    .iter()
                    .zip(decided)
                    .map(|(j, (c, root))| {
                        let (diff_root, path_anchors) = decision_to_wire(root);
                        WorkerJob {
                            argv: j.argv.clone(),
                            streams: j.streams.clone(),
                            changed_is_file: *c,
                            diff_root,
                            path_anchors,
                        }
                    })
                    .collect(),
                stdin: stdin.clone(),
                files: files.clone(),
            };
            WorkerBatch {
                streams: batch.jobs.iter().map(|j| j.streams.clone()).collect(),
                input: serde_json::to_vec(&input).expect("a worker input serializes"),
            }
        })
        .collect();
    let run = Workers {
        manifest: manifest_path,
        w,
    };
    let (out, whole, claims_failed) = run_workers(&run, &batches);
    publish_traces();
    write_run_stdout(out, whole && !claims_failed)
}

/// After every worker has ended and every job write is done (TLS-109):
/// publish each worker's spooled trace, then this process's own, to their
/// trace files through the claim. A trace that is an output's or an input's
/// alias is refused (a stderr line, no trace), never the output.
fn publish_traces() {
    claim::publish_spools();
    al_sem::engine::perf_trace::publish_file(claim::open_trace);
}

/// `alsem batch --worker <b>`: the batch its parent wrote on stdin (a
/// [`WorkerInput`]), in this process, then its lines. It reads no manifest
/// and decides nothing its parent decided (#277 final r1 FR-3).
fn run_worker(b: u32) -> ExitCode {
    use std::io::Read;
    let mut bytes = Vec::new();
    let input = std::io::stdin()
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())
        .and_then(|_| serde_json::from_slice::<WorkerInput>(&bytes).map_err(|e| e.to_string()));
    let input = match input {
        Ok(input) => input,
        Err(why) => return usage(format!("al-sem batch: worker {b}: {why}")),
    };
    // Seeded with the parent's stdin read and file reads: this process's
    // own stdin was its batch input.
    let reads = PlanReads::seeded(input.stdin, input.files);
    let mut planned = Vec::new();
    for (i, job) in input.jobs.iter().enumerate() {
        match parse_job(&job.argv) {
            Ok(c) => {
                // Decided by the parent: the worker probes nothing.
                let shipped = Some((
                    job.changed_is_file,
                    decision_from_wire(job.diff_root.clone(), &job.path_anchors),
                ));
                let (c, cx) = decide(c, PlanCx::new(&reads), shipped);
                planned.push(plan(c, true, &cx));
            }
            Err(why) => return usage(format!("al-sem batch: batch {b} job {i}: {why}")),
        }
    }
    let streams: Vec<JobStreams> = input.jobs.into_iter().map(|j| j.streams).collect();
    let lines = run_one_batch(b, &streams, planned);
    #[cfg(debug_assertions)]
    al_sem::engine::batch::worker::test_seam_die(b);
    report_peak(b);
    let code = print_lines(&lines);
    // A failed claim reaches the parent through this exit, not the folder.
    if claim::failed() {
        return ExitCode::from(claim::FAILED_EXIT);
    }
    code
}

/// The run's job lines on stdout (D2.2).
fn print_lines(lines: &[JobLine]) -> ExitCode {
    let mut out = Vec::new();
    for line in lines {
        out.extend(serde_json::to_vec(line).expect("a job line serializes"));
        out.push(b'\n');
    }
    write_run_stdout(out, true)
}

/// Write the run's stdout: exit 0, or 1 when the write fails, a claim of this
/// process failed (TLS-109), or `whole` is false (a worker died without its
/// lines or a worker's claim failed).
fn write_run_stdout(out: Vec<u8>, whole: bool) -> ExitCode {
    let failed = !whole || claim::failed();
    let code = replay(
        &JobOutput {
            actions: vec![WriteAction::Stdout(out)],
            exit: if failed { 1 } else { exit::CLEAN },
        },
        1,
    );
    ExitCode::from(code)
}

/// Whether `command` walks the sited graph beside the model
/// (`ViewNeeds::MODEL_SITED`): a callers' context prove question or explain
/// with `--callers-context` (agent-tasks design §6), `query touches
/// --field --from` asked up (`up` or the default `both`, either universe:
/// R0's reverse walk names the callers; design §7), and `query touches
/// --from` asked up cross-app (`up.throughDependency`, callers-through-
/// dependency design r2). Each job's demand states the same rule. A resident
/// engine then pins with `pin_sited`.
fn reads_sited(command: &Commands) -> bool {
    match command {
        Commands::Prove(p) => {
            al_sem::engine::l5::callers_context::CallersQuestion::parse(&p.question).is_some()
        }
        Commands::Explain(e) => e.callers_context,
        Commands::Query(q) => match &q.command {
            QueryCommands::Touches(t) => {
                t.from.is_some() && t.direction != "down" && (t.field.is_some() || !t.single_app)
            }
            QueryCommands::Effects(_) => false,
        },
        // ENG-255: the event-roots part reads the production sited graph.
        Commands::Tests(t) => t.part.as_deref() == Some("event-roots"),
        _ => false,
    }
}

/// A job's kind for the peak table (D12): its command and its view's
/// universe. `None`: `batch`, `policy explain`, `cache prune` (no job).
fn job_kind(command: &Commands) -> Option<JobKind> {
    let universe = |single_app: bool| match single_app {
        true => ViewUniverse::SingleApp,
        false => ViewUniverse::CrossApp,
    };
    Some(match command {
        Commands::Analyze(a) => ("analyze", universe(a.single_app)),
        // `--include-reads` has its own, larger admission row (#246).
        Commands::Digest(d) if d.include_reads => ("digest reads", universe(d.single_app)),
        Commands::Digest(d) => ("digest", universe(d.single_app)),
        Commands::Prove(p) => ("prove", universe(p.single_app)),
        // No measured row yet: `explain` takes the table's largest (admission).
        Commands::Explain(e) => ("explain", universe(e.single_app)),
        Commands::Fingerprint(f) => ("fingerprint", universe(fingerprint_single_app(f))),
        // ENG-253: the raise view has its own rows (measured in step 0), and
        // `--cross-app` goes with it only (a plain `--cross-app` is refused).
        Commands::Diff(d) if !d.entry.is_empty() || !d.entry_kind.is_empty() || d.raises => {
            ("diff raises", universe(!d.cross_app))
        }
        Commands::Diff(_) => ("diff", ViewUniverse::SingleApp),
        Commands::Events(e) => match &e.command {
            EventsCommands::Fanout(f) => ("events fanout", universe(f.single_app)),
            EventsCommands::Chains(c) => ("events chains", universe(c.single_app)),
            // No measured row yet: takes the table's largest (admission).
            EventsCommands::Table(t) => ("events table", universe(t.single_app)),
            // No measured row yet: takes the table's largest (admission).
            EventsCommands::Contract(c) => ("events contract", universe(c.single_app)),
        },
        Commands::Policy(PolicyCli {
            command: PolicyCommands::Check(c),
        }) => ("policy check", universe(c.single_app)),
        Commands::Query(q) => match &q.command {
            QueryCommands::Touches(t) => ("query touches", universe(t.single_app)),
            QueryCommands::Effects(e) => ("query effects", universe(e.single_app)),
        },
        Commands::Graph(_) => ("graph", ViewUniverse::CrossApp),
        Commands::Tests(t) if matches!(t.part.as_deref(), Some("roots" | "event-roots")) => {
            ("tests", universe(t.single_app))
        }
        Commands::Tests(t) if matches!(t.part.as_deref(), Some("select" | "event-select")) => {
            ("tests-select", ViewUniverse::CrossApp)
        }
        Commands::Tests(_) => return None,
        // The main part runs digest's plan over the roots; the up part
        // builds the program and its sited graph, as `graph` does.
        Commands::Impact(t) if t.part.as_deref() == Some("main") => {
            ("digest", universe(t.single_app))
        }
        Commands::Impact(t) if t.part.as_deref() == Some("up") => ("graph", universe(t.single_app)),
        Commands::Impact(_) => return None,
        Commands::Policy(_)
        | Commands::Cache(_)
        | Commands::Batch(_)
        | Commands::EngineHost(_)
        | Commands::EngineAsk(_)
        | Commands::Mcp(_) => return None,
    })
}

/// Whether a fingerprint job's view is single-app. Read only for a job that
/// passed its validation (FR-14), so its format resolves.
fn fingerprint_single_app(f: &FingerprintCli) -> bool {
    default_format(f.format.as_deref(), f.shard.is_some(), f.inventory_only).is_ok_and(|format| {
        reads_single_app(
            &format,
            f.shard.is_some(),
            fingerprint_flags(f).is_query_requested(),
            !f.routine.is_empty(),
            f.inventory_only,
            f.single_app,
        )
    })
}

/// One batch: every workspace read once with the union of its jobs' needs
/// (D3), the jobs made off those reads in a loop (FR-12), then the driver
/// over all of them.
fn run_one_batch(b: u32, streams: &[JobStreams], planned: Vec<Planned>) -> Vec<JobLine> {
    let reader = WorkspaceReader::new(planned.iter().flat_map(Planned::reads).collect::<Vec<_>>());
    let slots: Vec<Slot> = planned.iter().map(|_| Slot::new()).collect();
    let jobs = make_jobs(planned, &reader, &slots);
    let jobs: Vec<(&dyn Job, JobStreams)> = jobs
        .iter()
        .map(|job| &**job as &dyn Job)
        .zip(streams.iter().cloned())
        .collect();
    run_batch(b, &jobs)
}

/// Write `actions` in order; a failed write ends them with `fail`.
fn write_actions(actions: Vec<WriteAction>, fail: u8) -> Result<(), ExitCode> {
    match replay(&JobOutput { actions, exit: 0 }, fail) {
        0 => Ok(()),
        code => Err(ExitCode::from(code)),
    }
}

/// Write `bytes` to stdout.
fn write_stdout(bytes: impl Into<Vec<u8>>, fail: u8) -> Result<(), ExitCode> {
    write_actions(vec![WriteAction::Stdout(bytes.into())], fail)
}

/// Write each line plus `\n` to stderr (the lines a command prints after its output).
fn write_stderr_lines(lines: &[String], fail: u8) -> Result<(), ExitCode> {
    write_actions(lines.iter().map(|l| WriteAction::line(l)).collect(), fail)
}

// ── graph command ────────────────────────────────────────────────────────────

fn plan_graph(g: GraphCli) -> Planned {
    ready(
        &g.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let (g, inputs) = hold(slot, (g, inputs));
            Box::new(al_sem::program::impact_graph::GraphJob {
                inputs,
                workspace: Path::new(&g.workspace),
                out: g.out.as_deref(),
                keep_local_sources: g.keep_local_sources,
            })
        },
    )
}

// ── tests (agent-tasks design §4) ────────────────────────────────────────────

/// A part of `alsem tests` as a job: `--part roots` over the production
/// model, `--part select` over a test universe's sited graph (its read takes
/// the universe's injected inputs).
fn plan_tests(t: TestsCli, cx: &PlanCx) -> Planned {
    use al_sem::engine::test_select::jobs::{RootsAsk, RootsJob, SelectJob};
    use al_sem::engine::test_select::scope::ScopeRequest;
    match t.part.as_deref() {
        Some("roots") => {
            let modes = [!t.routine.is_empty(), !t.file.is_empty(), t.diff.is_some()]
                .iter()
                .filter(|m| **m)
                .count();
            if modes != 1 {
                return failed(
                    "al-sem: tests: give one of --routine, --file, or --diff",
                    exit::CONFIG_ERROR,
                    1,
                );
            }
            let ask = if !t.routine.is_empty() {
                RootsAsk::Routines(t.routine.clone())
            } else if !t.file.is_empty() {
                RootsAsk::Files(t.file.clone())
            } else {
                let diff = t.diff.clone().unwrap_or_default();
                let text = match diff.as_str() {
                    "-" => match cx.stdin_text() {
                        Some(text) => text.to_string(),
                        None => {
                            return failed(
                                "al-sem: tests: failed to read diff from stdin",
                                exit::CONFIG_ERROR,
                                1,
                            );
                        }
                    },
                    path => match FileInput::read_with(path.into(), &|p| cx.read(p)).text() {
                        Ok(s) => s.to_string(),
                        Err(err) => {
                            return failed(
                                format!("al-sem: tests: could not read diff file '{path}': {err}"),
                                exit::CONFIG_ERROR,
                                1,
                            );
                        }
                    },
                };
                let root = match decided_root(cx, true) {
                    Ok(r) => r,
                    Err(line) => return failed(line, exit::CONFIG_ERROR, 1),
                };
                RootsAsk::Diff { text, root }
            };
            let scope = ScopeRequest {
                test_apps: absolute_test_apps(&t.test_app),
            };
            let single_app = t.single_app;
            ready(
                &t.workspace.clone(),
                WorkspaceNeeds::default(),
                move |slot, inputs| {
                    let inputs = hold(slot, inputs);
                    Box::new(RootsJob {
                        inputs,
                        single_app,
                        ask,
                        scope,
                    })
                },
            )
        }
        Some("select") => {
            let universe = t.universe();
            let injected = universe.injected();
            let roots = t.root_id.clone();
            let probes = t.probe_id.clone();
            let path = PathBuf::from(&t.workspace);
            let needs = WorkspaceNeeds::default();
            Planned::Ready {
                reads: vec![(path.clone(), needs)],
                make: Box::new(move |reader, slot| {
                    let read = reader.read_scoped(&path, needs, &injected);
                    let inputs = hold(slot, HandOff::new(read));
                    Box::new(SelectJob::new(inputs, universe, roots).with_probes(probes))
                }),
            }
        }
        Some("event-roots") => {
            let scope = ScopeRequest {
                test_apps: absolute_test_apps(&t.test_app),
            };
            let (single_app, events) = (t.single_app, t.event.clone());
            ready(
                &t.workspace.clone(),
                WorkspaceNeeds::default(),
                move |slot, inputs| {
                    let inputs = hold(slot, inputs);
                    Box::new(al_sem::engine::test_select::events::EventRootsJob {
                        inputs,
                        single_app,
                        events,
                        scope,
                    })
                },
            )
        }
        Some("event-select") => {
            let publishers = match al_sem::engine::test_select::events::parse_ask(
                &t.publisher,
                &t.publisher_arm,
                &t.raiser,
            ) {
                Ok(p) => p,
                Err(e) => return failed(format!("al-sem: {e}"), exit::CONFIG_ERROR, 1),
            };
            let universe = t.universe();
            let injected = universe.injected();
            let echo = t.raiser.clone();
            let path = PathBuf::from(&t.workspace);
            let needs = WorkspaceNeeds::default();
            Planned::Ready {
                reads: vec![(path.clone(), needs)],
                make: Box::new(move |reader, slot| {
                    let read = reader.read_scoped(&path, needs, &injected);
                    let inputs = hold(slot, HandOff::new(read));
                    Box::new(al_sem::engine::test_select::events::EventSelectJob::new(
                        inputs, universe, publishers, echo,
                    ))
                }),
            }
        }
        Some(other) => failed(
            format!("al-sem: tests: unknown --part '{other}'"),
            exit::CONFIG_ERROR,
            1,
        ),
        None => failed(
            "al-sem: tests runs several parts and is not a batch job",
            exit::CONFIG_ERROR,
            1,
        ),
    }
}

/// `alsem tests`: the roots part, then a select part per test universe, each
/// run in this process as its own command, then the answer
/// (`test_select::run::orchestrate`, the MCP tool's own path).
fn run_tests_cmd(t: TestsCli) -> ExitCode {
    use al_sem::engine::test_select::render::{RenderOpts, TierPick};
    if !["human", "json"].contains(&t.format.as_str()) {
        eprintln!(
            "al-sem tests: invalid --format '{}'. Expected: human | json",
            t.format
        );
        return ExitCode::from(1);
    }
    if t.events {
        // ENG-255: `--events` asks about every publisher, never a change.
        let refused = [
            (!t.routine.is_empty(), "--routine"),
            (!t.file.is_empty(), "--file"),
            (t.diff.is_some(), "--diff"),
            (t.tier.is_some(), "--tier"),
            (t.max_tests.is_some(), "--max-tests"),
            (t.schema.is_some(), "--schema"),
        ];
        if let Some((_, flag)) = refused.iter().find(|r| r.0) {
            eprintln!("al-sem tests: --events does not take {flag}");
            return ExitCode::from(1);
        }
    } else if !t.event.is_empty() {
        eprintln!("al-sem tests: --event goes with --events");
        return ExitCode::from(1);
    }
    let tier = match TierPick::parse(t.tier.as_deref().unwrap_or("local")) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let opts = RenderOpts {
        tier,
        max_tests: t.max_tests,
        json: t.format == "json",
        surface: t.surface,
        single_app: t.single_app,
        schema: t.schema.unwrap_or(3),
    };
    if t.parts_from_parent {
        // TLS-253: under `alsem mcp`, the parts come from the parent; the
        // roots part (the production one) reads the call's diff.
        let (parent, diff) = match Parent::open() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("al-sem: tests: {e}");
                return ExitCode::from(1);
            }
        };
        let parent = RefCell::new(parent);
        let mut run = |target: al_sem::engine::test_select::run::Target<'_>,
                       argv: Vec<String>|
         -> Result<serde_json::Value, String> {
            let production = matches!(target, al_sem::engine::test_select::run::Target::Production);
            let stdin = production.then(|| diff.clone()).flatten();
            parent.borrow_mut().part(target, argv, stdin)
        };
        let answer = al_sem::engine::test_select::run::orchestrate(&t.request(), opts, &mut run);
        return finish_compose(
            parent.into_inner(),
            answer.map(|r| Composed {
                text: r.text,
                exit: r.exit,
                outcome: None,
                summary: r.summary,
            }),
        );
    }
    let mut run = |_: al_sem::engine::test_select::run::Target<'_>,
                   argv: Vec<String>|
     -> Result<serde_json::Value, String> { run_tests_part(&argv) };
    match al_sem::engine::test_select::run::orchestrate(&t.request(), opts, &mut run) {
        Ok(r) => {
            let out = JobOutput::text(t.out.as_deref(), Ok((r.text, r.exit)));
            ExitCode::from(al_sem::engine::batch::output::replay(&out, 1))
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

/// TLS-253: send a composed answer (or the coordinator's error) to the
/// parent; the parent prints nothing of this process's.
fn finish_compose(parent: Parent, answer: Result<Composed, String>) -> ExitCode {
    match parent.finish(answer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("al-sem: {e}");
            ExitCode::from(1)
        }
    }
}

/// One part of `alsem tests`, run in this process: its JSON, or its stderr.
fn run_tests_part(argv: &[String]) -> Result<serde_json::Value, String> {
    let command = parse_job(argv)?;
    let cx = PlanCx::new(&PlanReads::process());
    let (command, cx) = decide(command, cx, None);
    let planned = plan(command, false, &cx);
    let reader = reader_for(planned.reads(), &cx);
    let slots = [Slot::new()];
    let jobs = make_jobs(vec![planned], &reader, &slots);
    let out = al_sem::engine::batch::standalone_output(&*jobs[0]);
    part_json(&out)
}

/// A part's answer: its stdout's JSON, or (a failure) its message.
fn part_json(out: &JobOutput) -> Result<serde_json::Value, String> {
    use al_sem::engine::batch::output::WriteAction;
    let stdout: Vec<u8> = out
        .actions
        .iter()
        .filter_map(|a| match a {
            WriteAction::Stdout(b) => Some(b.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    if out.exit != 0 || stdout.is_empty() {
        return Err(out.message().trim_end().to_string());
    }
    serde_json::from_slice(&stdout).map_err(|e| format!("tests: a part's answer is no JSON: {e}"))
}

// ── impact (agent-tasks design §8) ───────────────────────────────────────────

/// A part of `alsem impact` as a job: `--part main` over the production
/// model, `--part up` over its sited graph.
fn plan_impact(t: ImpactCli, cx: &PlanCx) -> Planned {
    use al_sem::engine::impact::jobs::{MainAsk, MainJob, UpAsk, UpJob};
    use al_sem::engine::test_select::scope::ScopeRequest;
    // Every part refuses it, not only the ones that read the decision (#363 §5).
    if !(t.path_anchor.is_empty() || t.part.as_deref() == Some("main") && t.diff.is_some()) {
        return failed(PATH_ANCHOR_SCOPE, exit::CONFIG_ERROR, 1);
    }
    match t.part.as_deref() {
        Some("main") => {
            let modes = [!t.routine.is_empty(), !t.file.is_empty(), t.diff.is_some()]
                .iter()
                .filter(|m| **m)
                .count();
            if modes != 1 {
                return failed(
                    "al-sem: impact: give one of --routine, --file, or --diff",
                    exit::CONFIG_ERROR,
                    1,
                );
            }
            let ask = if !t.routine.is_empty() {
                MainAsk::Routines(t.routine.clone())
            } else if !t.file.is_empty() {
                MainAsk::Files(t.file.clone())
            } else {
                let diff = t.diff.clone().unwrap_or_default();
                let text = match diff.as_str() {
                    "-" => match cx.stdin_text() {
                        Some(text) => text.to_string(),
                        None => {
                            return failed(
                                "al-sem: impact: failed to read diff from stdin",
                                exit::CONFIG_ERROR,
                                1,
                            );
                        }
                    },
                    path => match FileInput::read_with(path.into(), &|p| cx.read(p)).text() {
                        Ok(s) => s.to_string(),
                        Err(err) => {
                            return failed(
                                format!("al-sem: impact: could not read diff file '{path}': {err}"),
                                exit::CONFIG_ERROR,
                                1,
                            );
                        }
                    },
                };
                let root = match decided_root(cx, true) {
                    Ok(r) => r,
                    Err(line) => return failed(line, exit::CONFIG_ERROR, 1),
                };
                MainAsk::Diff { text, root }
            };
            let scope = ScopeRequest {
                test_apps: absolute_test_apps(&t.test_app),
            };
            let single_app = t.single_app;
            let summaries = t.summaries;
            let extra_roots = t.root_id.clone();
            // The base side reads the current workspace's packages and the
            // source dependencies from disk (agent-tasks B2 §10.6).
            let injected = al_sem::program::inputs::Injected {
                sources: t.source_dep.iter().map(PathBuf::from).collect(),
                package_roots: t.package_root.iter().map(PathBuf::from).collect(),
            };
            let path = PathBuf::from(t.ws());
            let needs = WorkspaceNeeds::default();
            Planned::Ready {
                reads: vec![(path.clone(), needs)],
                make: Box::new(move |reader, slot| {
                    let read = reader.read_scoped(&path, needs, &injected);
                    let inputs = hold(slot, HandOff::new(read));
                    Box::new(MainJob {
                        inputs,
                        single_app,
                        ask,
                        scope,
                        summaries,
                        extra_roots,
                        root_batch: None,
                    })
                }),
            }
        }
        Some("up") => {
            let mut config_entries: Vec<(String, u16)> = Vec::new();
            for e in &t.config_entry {
                match e.rsplit_once('=').map(|(id, m)| (id, m.parse::<u16>())) {
                    Some((id, Ok(mask))) if !id.is_empty() => {
                        config_entries.push((id.to_string(), mask));
                    }
                    _ => {
                        return failed(
                            format!(
                                "al-sem: impact: --config-entry '{e}' is not <StableRoutineId>=<kind mask>"
                            ),
                            exit::CONFIG_ERROR,
                            1,
                        );
                    }
                }
            }
            let ask = UpAsk {
                roots: t.root_id.clone(),
                assume_no_dependents: t.no_dependents,
                detail: t.detail,
                single_app: t.single_app,
                config_entries,
            };
            ready(t.ws(), WorkspaceNeeds::default(), move |slot, inputs| {
                let inputs = hold(slot, inputs);
                Box::new(UpJob::new(inputs, ask))
            })
        }
        Some(other) => failed(
            format!("al-sem: impact: unknown --part '{other}'"),
            exit::CONFIG_ERROR,
            1,
        ),
        None => failed(
            "al-sem: impact runs several parts and is not a batch job",
            exit::CONFIG_ERROR,
            1,
        ),
    }
}

/// `alsem impact`: the comparison tuple (git, read only), then the main
/// part, the up part and a select part per test universe, each run in this
/// process as its own command, then the answer (`impact::run::orchestrate`,
/// the MCP tool's own path).
fn run_impact_cmd(t: ImpactCli) -> ExitCode {
    use al_sem::engine::impact::compare;
    use al_sem::engine::impact::render::RenderOpts;
    if let Some(src) = &t.from_json {
        return impact_from_json(src);
    }
    // TLS-253: under `alsem mcp` the parts (and the diff text) come from the
    // parent, and the answer (or a refusal) goes back to it.
    let composing = if t.parts_from_parent {
        match Parent::open() {
            Ok((parent, diff)) => Some((RefCell::new(parent), diff)),
            Err(e) => {
                eprintln!("al-sem: impact: {e}");
                return ExitCode::from(1);
            }
        }
    } else {
        None
    };
    let refused = if !["human", "json"].contains(&t.format.as_str()) {
        let e = format!(
            "al-sem impact: invalid --format '{}'. Expected: human | json",
            t.format
        );
        Some((e, 1))
    } else {
        impact_modes(&t).err().map(|e| (e, exit::CONFIG_ERROR))
    };
    if let Some((e, code)) = refused {
        if let Some((parent, _)) = composing {
            return finish_compose(parent.into_inner(), Err(e));
        }
        eprintln!("{e}");
        return ExitCode::from(code);
    }
    let ws = Path::new(t.ws());
    let read_diff = |d: &str| -> Result<String, String> {
        if d == "-" {
            if let Some((_, diff)) = &composing {
                return Ok(diff.clone().unwrap_or_default());
            }
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
                .map_err(|_| "al-sem: impact: failed to read diff from stdin".to_string())?;
            Ok(s)
        } else {
            std::fs::read_to_string(d)
                .map_err(|e| format!("al-sem: impact: could not read diff file '{d}': {e}"))
        }
    };
    // The tuple, and the diff text the main part reads on stdin. An error is
    // (the CLI's line, the bare message an MCP answer carries).
    let prepared = (|| -> Result<_, (String, String)> {
        let diff = |d: &str| read_diff(d).map_err(|e| (e.clone(), e));
        let git = |e: String| (format!("al-sem {e}"), e);
        Ok(if let (Some(rev), Some(d)) = (&t.base, &t.diff) {
            let text = diff(d)?;
            let c = compare::for_base_and_diff(ws, rev, &text).map_err(git)?;
            (c, Some(text))
        } else if let Some(rev) = &t.base {
            let (c, text) = compare::for_base(ws, rev).map_err(git)?;
            (c, Some(text))
        } else if let Some(d) = &t.diff {
            let text = diff(d)?;
            (compare::for_input("diff", ws, Some(&text)), Some(text))
        } else if !t.file.is_empty() {
            (compare::for_input("files", ws, None), None)
        } else {
            (compare::for_input("routines", ws, None), None)
        })
    })();
    let (cmp, diff_text) = match prepared {
        Ok(p) => p,
        Err((line, message)) => {
            if let Some((parent, _)) = composing {
                return finish_compose(parent.into_inner(), Err(message));
            }
            eprintln!("{line}");
            return ExitCode::from(exit::CONFIG_ERROR);
        }
    };
    let opts = RenderOpts::new(t.format == "json", t.max_roots, t.detail)
        .with_surface(t.surface)
        .with_single_app(t.single_app);
    let mut run = |target: al_sem::engine::test_select::run::Target<'_>,
                   argv: Vec<String>|
     -> Result<serde_json::Value, String> {
        let stdin = argv
            .iter()
            .any(|a| a == "--diff=-")
            .then(|| diff_text.clone())
            .flatten();
        match &composing {
            Some((parent, _)) => parent.borrow_mut().part(target, argv, stdin),
            None => run_part_with_stdin(&argv, stdin),
        }
    };
    // The base side (B2): the copy is made under the cache's folder (or the
    // system's temporary folder without a cache); the base part runs here.
    let req = t.request();
    let cache = (!t.no_base_cache)
        .then(al_sem::engine::impact::cache::Cache::default_dir)
        .flatten()
        .map(|d| al_sem::engine::impact::cache::Cache::new(d, Default::default()));
    // Under MCP the front end's folder for this call: it removes it once
    // this process has ended, killed by a cancel or not (TLS-253, sol r2).
    let scratch = composing
        .as_ref()
        .and_then(|(p, _)| p.borrow().scratch())
        .unwrap_or_else(|| al_sem::engine::impact::before::scratch_for(cache.as_ref()));
    // The live workspace's anchors, decided once by the decision the main part
    // makes (same builder, this process), for the base run (#363 spec §5).
    let anchors = {
        let reads = PlanReads::process();
        match diff_root_of(&Commands::Impact(t.clone()), &PlanCx::new(&reads)) {
            Some(Ok(p)) => p.anchor_spellings(),
            _ => Vec::new(),
        }
    };
    let mut bcx = req.delta.then(|| al_sem::engine::impact::before::BaseCx {
        cache,
        scratch,
        diff_text: diff_text.clone().unwrap_or_default(),
        anchors,
        // TLS-28: the base side's part shares no graph with a later part.
        run: Box::new(|argv: Vec<String>, stdin: String| match &composing {
            Some((parent, _)) => parent.borrow_mut().base(argv, stdin),
            None => al_sem::engine::batch::sited_cache::without_sited_cache(|| {
                run_part_with_stdin(&argv, Some(stdin))
            }),
        }),
    });
    // The main part's inputs stamp, as the parent's engine reported it (a
    // one-shot run has none).
    let stamp = || composing.as_ref().and_then(|(p, _)| p.borrow().stamp());
    // TLS-28: the parts run one after another in this process; a part that
    // reads only the sited graph runs on the one an earlier part built from
    // the same inputs (spec 2026-11-12-impact-shared-sited).
    let answer = al_sem::engine::batch::sited_cache::with_sited_cache(|| {
        al_sem::engine::impact::run::orchestrate_with(
            &req,
            cmp,
            opts,
            &mut run,
            &stamp,
            bcx.as_mut(),
        )
    });
    drop(bcx);
    if let Some((parent, _)) = composing {
        return finish_compose(
            parent.into_inner(),
            answer.map(|r| Composed {
                text: r.text,
                exit: r.exit,
                outcome: Some(r.outcome.to_string()),
                summary: r.summary,
            }),
        );
    }
    match answer {
        Ok(r) => {
            let out = JobOutput::text(t.out.as_deref(), Ok((r.text, r.exit)));
            ExitCode::from(al_sem::engine::batch::output::replay(&out, 1))
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

/// `alsem impact --from-json <file|->` (TLS-249): the human answer of a saved
/// JSON answer, rendered by the one human renderer from the document alone. A
/// document it cannot trust is refused (exit 3, a configuration error), never
/// rendered with defaults.
fn impact_from_json(src: &str) -> ExitCode {
    let text = if src == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map(|_| s)
    } else {
        std::fs::read_to_string(src)
    };
    let doc: serde_json::Value = match text
        .map_err(|e| format!("could not read '{src}': {e}"))
        .and_then(|t| serde_json::from_str(&t).map_err(|e| format!("'{src}' is not JSON: {e}")))
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("al-sem impact: --from-json: {e}");
            return ExitCode::from(exit::CONFIG_ERROR);
        }
    };
    match al_sem::engine::impact::render::render_human(&doc) {
        // As the computing path prints (a closed pipe is no panic, Fable r1).
        Ok(r) => {
            let out = JobOutput::text(None, Ok((r.text, r.exit)));
            ExitCode::from(al_sem::engine::batch::output::replay(&out, 1))
        }
        Err(e) => {
            eprintln!("al-sem impact: --from-json: {e}");
            ExitCode::from(exit::CONFIG_ERROR)
        }
    }
}

/// One part, run in this process with `stdin` as its stdin text (a diff
/// the front already read): its JSON, or its stderr.
fn run_part_with_stdin(
    argv: &[String],
    stdin: Option<String>,
) -> Result<serde_json::Value, String> {
    let command = parse_job(argv)?;
    let reads = match stdin {
        Some(text) => PlanReads::seeded(
            Some(al_sem::engine::batch::worker::StdinRead::Text(text)),
            Default::default(),
        ),
        None => PlanReads::process(),
    };
    let cx = PlanCx::new(&reads);
    let (command, cx) = decide(command, cx, None);
    let planned = plan(command, false, &cx);
    let reader = reader_for(planned.reads(), &cx);
    let slots = [Slot::new()];
    let jobs = make_jobs(vec![planned], &reader, &slots);
    let out = al_sem::engine::batch::standalone_output(&*jobs[0]);
    part_json(&out)
}

// ── query commands ───────────────────────────────────────────────────────────

const VALID_QUERY_FORMATS: &[&str] = &["human", "json"];

fn plan_query_touches(t: QueryTouchesCli) -> Planned {
    if !VALID_QUERY_FORMATS.contains(&t.format.as_str()) {
        return failed(
            format!(
                "al-sem query touches: invalid --format '{}'. Expected: human | json",
                t.format
            ),
            1,
            1,
        );
    }
    let direction = match Direction::parse(&t.direction) {
        Ok(d) => d,
        Err(msg) => return failed(msg, 1, 1),
    };
    // Round 2 G8: `--op-family` ships one value, on the workspace-global
    // table list only.
    let writes_only = match t.op_family.as_deref() {
        None => false,
        Some("write") if t.from.is_none() && t.field.is_none() => true,
        Some("write") => {
            return failed(
                "al-sem query touches: --op-family lists the workspace-global table sites; \
                 it takes no --from or --field"
                    .to_string(),
                1,
                1,
            );
        }
        Some(other) => {
            return failed(
                format!("al-sem query touches: invalid --op-family '{other}'. Expected: write"),
                1,
                1,
            );
        }
    };
    // `--direction down` without `--from` is rejected by `render_query_touches`
    // itself, not duplicated here: one rule in one place, and the golden family
    // covers it end to end (a second copy could drift and would test nothing).
    ready(
        &t.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (t, inputs, version) = hold(slot, (t, inputs, version));
            Box::new(
                QueryJob::touches(
                    inputs,
                    &t.table,
                    t.from.as_deref(),
                    direction,
                    t.all,
                    version,
                    t.deterministic,
                    t.single_app,
                )
                .list_callers(t.callers)
                .writes_only(writes_only)
                .field(t.field.as_deref())
                .show_source(t.show_source)
                .surface(t.surface)
                .schema(t.schema.unwrap_or(5))
                .written(t.format == "json", t.out.as_deref()),
            )
        },
    )
}

fn plan_query_effects(e: QueryEffectsCli) -> Planned {
    if !VALID_QUERY_FORMATS.contains(&e.format.as_str()) {
        return failed(
            format!(
                "al-sem query effects: invalid --format '{}'. Expected: human | json",
                e.format
            ),
            1,
            1,
        );
    }
    ready(
        &e.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (e, inputs, version) = hold(slot, (e, inputs, version));
            Box::new(
                QueryJob::effects(inputs, &e.routine, version, e.deterministic, e.single_app)
                    .all_rows(e.all)
                    .show_source(e.show_source)
                    .surface(e.surface)
                    .schema(e.schema.unwrap_or(5))
                    .written(e.format == "json", e.out.as_deref()),
            )
        },
    )
}

// ── policy check command ─────────────────────────────────────────────────────

fn plan_policy_check(c: PolicyCheckCli, cx: &PlanCx) -> Planned {
    use al_sem::engine::gate::policy::pipeline::{
        PolicyCheck, PolicyCheckOptions, PolicyJob, policy_request,
    };

    // Validate --format (human | json | sarif). al-sem writes the message + exit 1.
    const VALID_FORMATS: &[&str] = &["human", "json", "sarif"];
    if !VALID_FORMATS.contains(&c.format.as_str()) {
        return failed(
            format!("al-sem policy check: invalid --format '{}'", c.format),
            1,
            1,
        );
    }

    // The policy is read and resolved here, before the workspace: a bad one
    // is a job with no view, which reads nothing and counts for no admission
    // row (#277 final r2 R2-4).
    let workspace = Path::new(&c.workspace);
    let request = RequestInputs::read_with(
        workspace,
        policy_request(c.policy.as_deref(), c.no_policy),
        None,
        &|p| cx.exists(p),
        &|p| cx.read(p),
    );
    let check = match PolicyCheck::resolve(workspace, &request) {
        Ok(check) => check,
        Err(early) => {
            return Planned::Failed(Failed {
                output: early.into_output(),
                write_failure_exit: 1,
            });
        }
    };
    ready(
        &c.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (c, inputs, request, version) = hold(slot, (c, inputs, request, version));
            let opts = PolicyCheckOptions {
                inputs,
                request,
                format: &c.format,
                out: c.out.as_deref(),
                deterministic: c.deterministic,
                strict: c.strict,
                driver_version: version,
                single_app: c.single_app,
            };
            Box::new(PolicyJob::resolved(opts, check))
        },
    )
}

// ── policy explain command ───────────────────────────────────────────────────

fn run_policy_explain_cmd(e: PolicyExplainCli) -> ExitCode {
    use al_sem::engine::gate::policy::pipeline::{PolicyExplainOptions, run_policy_explain};

    // al-sem validates --format against {human, json} but IGNORES it (always human).
    const VALID_FORMATS: &[&str] = &["human", "json"];
    if !VALID_FORMATS.contains(&e.format.as_str()) {
        eprintln!("al-sem policy explain: invalid --format '{}'", e.format);
        return ExitCode::from(1);
    }

    let workspace = std::path::Path::new(&e.workspace);
    let opts = PolicyExplainOptions {
        workspace,
        rule_id: &e.rule,
        policy_path: e.policy.as_deref(),
    };

    let outcome = run_policy_explain(&opts);

    if let Some(stdout) = &outcome.stdout
        && let Err(code) = write_stdout(stdout.as_str(), 1)
    {
        return code;
    }
    if let Err(code) = write_stderr_lines(&outcome.stderr_lines, 1) {
        return code;
    }
    ExitCode::from(outcome.exit_code)
}

// ── diff command ────────────────────────────────────────────────────────────

fn plan_diff(d: DiffCli) -> Planned {
    use al_sem::engine::gate::diff::cli::{DiffCliOptions, DiffJob, diff_reads};
    use al_sem::engine::gate::diff::{CoveragePolicy, Severity};

    // Validate --format (human | json | sarif). al-sem writes the message + exit 1.
    const VALID_FORMATS: &[&str] = &["human", "json", "sarif"];
    if !VALID_FORMATS.contains(&d.format.as_str()) {
        return failed(
            format!(
                "unknown --format '{}'; valid: {}",
                d.format,
                VALID_FORMATS.join(", ")
            ),
            1,
            1,
        );
    }

    // Validate --coverage-policy (loose | strict).
    let coverage_policy = match d.coverage_policy.as_str() {
        "loose" => CoveragePolicy::Loose,
        "strict" => CoveragePolicy::Strict,
        other => {
            return failed(
                format!("--coverage-policy must be loose|strict (got '{other}')"),
                1,
                1,
            );
        }
    };

    // Validate --fail-on.
    let fail_on = match d.fail_on.as_deref() {
        None => None,
        Some("critical") => Some(Severity::Critical),
        Some("high") => Some(Severity::High),
        Some("medium") => Some(Severity::Medium),
        Some("low") => Some(Severity::Low),
        Some("info") => Some(Severity::Info),
        Some(_) => {
            return failed(
                "--fail-on must be one of: critical|high|medium|low|info",
                1,
                1,
            );
        }
    };

    let raise = al_sem::engine::gate::diff::raises::RaiseArgs {
        entries: d.entry.clone(),
        entry_kinds: d.entry_kind.clone(),
        raises: d.raises,
        cross_app: d.cross_app,
        all_events: d.all_events,
    };
    Planned::Ready {
        reads: diff_reads(&d.old, &d.new),
        make: Box::new(move |reader, slot| {
            let (d, version, raise) = hold(slot, (d, driver_version(), raise));
            let opts = DiffCliOptions {
                old_arg: &d.old,
                new_arg: &d.new,
                format: &d.format,
                out: d.out.as_deref(),
                coverage_policy,
                renames_path: d.renames.as_deref(),
                fail_on,
                strict: d.strict,
                deterministic: d.deterministic,
                driver_version: version,
                raise: Some(raise),
            };

            // An input error is found before any build, and before either side
            // is read: a job with no view.
            match DiffJob::new(opts, reader) {
                Ok(job) => Box::new(job),
                Err(early) => Box::new(Failed {
                    output: early.into_output(None),
                    write_failure_exit: 1,
                }),
            }
        }),
    }
}

const GROUP_BY_VALUES: &[&str] = &["object", "routine", "table", "detector", "file"];

// ── digest command ──────────────────────────────────────────────────────────

/// The exact stderr message emitted when `--order` is used with `digest`.
const ORDER_REJECTION: &str = "al-sem: digest --order is not supported by the Rust engine";

// Stdin, the plans' file reads and the paths a plan touched are the
// request's planning context ([`PlanCx`]), never process state: a `OnceLock`
// for stdin gave every later request of one process the first request's diff
// (context-server design r2 §4.3; review r1 #3, r2 #16).

/// Decide once whether `digest --changed`'s value exists as a path
/// (#277 final r1 FR-3): `decided` when a batch's parent decided it, else
/// the request's file system now. Only a value with no `.al` entry consults it
/// (#362).
fn pin_changed(command: &mut Commands, decided: Option<bool>, cx: &PlanCx) {
    if let Commands::Digest(d) = command
        && let Some(value) = &d.changed
    {
        d.changed_is_file = Some(decided.unwrap_or_else(|| cx.probe_exists(Path::new(value))));
    }
}

/// A digest's `--changed` decision, for its worker.
fn changed_is_file(command: &Commands) -> Option<bool> {
    match command {
        Commands::Digest(d) => d.changed_is_file,
        _ => None,
    }
}

/// What `--changed <value>` names: file inputs for a `.al` entry, else a diff
/// file when the caller found the path ([`pin_changed`]); planning never asks
/// the file system.
fn detect_changed(d: &DigestCli, value: &str) -> ChangedAutoDetect {
    auto_detect_changed_with(value, |_| {
        d.changed_is_file
            .expect("the caller decides --changed before planning (pin_changed)")
    })
}

/// The request's diff root as its caller decided it ([`PlanCx::diff_root_decided`]).
/// A plan that reads no changed path needs none (the workspace); one that does
/// and finds none is a caller that skipped [`decide`]: planning never decides
/// it itself.
fn decided_root(cx: &PlanCx, reads_paths: bool) -> Result<PathRoot, String> {
    match &cx.diff_root_decided {
        Some(root) => root.clone(),
        None if !reads_paths => Ok(PathRoot::default()),
        None => panic!("the caller decides the diff root before planning (decide)"),
    }
}

/// A digest's or explain's diff root (#77), decided once through `cx` (its
/// probes are the request's touched reads); `None` for every other command.
/// `--changed` must be pinned first ([`pin_changed`]).
fn diff_root_of(command: &Commands, cx: &PlanCx) -> Option<Result<PathRoot, String>> {
    match command {
        Commands::Digest(d) => Some(decide_diff_root(
            "digest",
            &d.workspace,
            d.diff_root.as_deref(),
            DigestInputs::of(d).reads_paths(),
            cx,
            None,
        )),
        // `explain --diff` reads its diff paths as digest does (one decision).
        Commands::Explain(e) => Some(decide_diff_root(
            "explain",
            &e.workspace,
            e.diff_root.as_deref(),
            e.diff.is_some(),
            cx,
            None,
        )),
        // `tests --diff` reads its diff paths as digest does (the roots part).
        Commands::Tests(t) if !matches!(t.part.as_deref(), Some("select" | "event-select")) => {
            Some(decide_diff_root(
                "tests",
                &t.workspace,
                t.diff_root.as_deref(),
                t.diff.is_some(),
                cx,
                None,
            ))
        }
        // `--path-anchor`: only the base part (`--part main --diff`) takes it,
        // and then it replaces the anchors (#363 spec §5).
        Commands::Impact(t)
            if !(t.path_anchor.is_empty()
                || t.part.as_deref() == Some("main") && t.diff.is_some()) =>
        {
            Some(Err(PATH_ANCHOR_SCOPE.into()))
        }
        Commands::Impact(t) if t.part.as_deref() != Some("up") => Some(decide_diff_root(
            "impact",
            t.ws(),
            t.diff_root.as_deref(),
            t.diff.is_some(),
            cx,
            (!t.path_anchor.is_empty()).then_some(t.path_anchor.as_slice()),
        )),
        _ => None,
    }
}

/// A digest's inputs with the `--changed` alias resolved (auto-detected into
/// diff / files / routines, mirroring cli/index.ts) and merged with the
/// explicit flags.
struct DigestInputs {
    files: Vec<String>,
    routines: Vec<String>,
    diff: Option<String>,
}

impl DigestInputs {
    fn of(d: &DigestCli) -> DigestInputs {
        let mut inputs = DigestInputs {
            files: d.file.clone(),
            routines: d.routine.clone(),
            diff: d.diff.clone(),
        };
        if let Some(changed) = d.changed.as_deref()
            && !changed.trim().is_empty()
        {
            match detect_changed(d, changed) {
                ChangedAutoDetect::Diff(p) => inputs.diff = Some(p),
                ChangedAutoDetect::Files(fs) => inputs.files.extend(fs),
                ChangedAutoDetect::Routines(rs) => inputs.routines.extend(rs),
            }
        }
        inputs
    }

    /// Whether a diff is read: a non-blank `--diff`, or `--changed` naming one.
    fn has_diff(&self) -> bool {
        self.diff.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    /// Whether changed paths are read: a diff, or file inputs (#339).
    fn reads_paths(&self) -> bool {
        self.has_diff() || !self.files.is_empty()
    }
}

/// What a digest's changed paths (a diff's and the file inputs, #77, #339) are
/// relative to, decided once per run ([`pin_diff_root`]). `--diff-root`: it
/// must be an existing folder; the workspace's path below it, first as spelled
/// (a symlinked workspace keeps its link name), else canonically; not inside
/// it is an error; a workspace that cannot be canonicalized is left to the
/// load's error. Else the nearest folder at or above the canonical workspace
/// holding `.git` (a folder, or a worktree's or submodule's file); none, or a
/// workspace that cannot be canonicalized: the workspace itself (auto mode
/// never fails). No changed path read (`reads_paths`, decided once by the
/// caller): the workspace, probing nothing. Every probe is recorded
/// ([`PlanCx::touch`]), so a batch job's reads hold `--diff-root` and the
/// workspace even when the probe fails. Every probe (`canonicalize`,
/// `metadata`, the `.git` checks, the current directory) is asked of the
/// request's [`PlanCx`]: a captured input, never the process directly
/// (review r2 #16).
/// `command` names the command in an error line (`digest`, `explain`).
///
/// With the root come the workspace's anchors (#363 spec §2, §4): its lexical
/// and canonical absolute locations ([`anchors_of`], the one builder), asked of
/// `cx` like every other probe, in every branch that reads paths; a failed probe
/// is no anchor, never an error. `anchors` (`impact --path-anchor`, the base
/// part) replaces them: given values that all drop give no anchors.
fn decide_diff_root(
    command: &str,
    workspace: &str,
    diff_root: Option<&str>,
    reads_paths: bool,
    cx: &PlanCx,
    anchors: Option<&[String]>,
) -> Result<PathRoot, String> {
    if !reads_paths {
        return Ok(PathRoot::default());
    }
    cx.touch(Path::new(workspace));
    let canonical_ws = cx.canonicalize(Path::new(workspace));
    let anchors = match anchors {
        Some(spellings) => PathRoot::with_spellings(DiffRoot::Workspace, spellings).anchors,
        None => anchors_of(
            cx.absolute(Path::new(workspace)).ok().as_deref(),
            canonical_ws.as_deref().ok(),
        ),
    };
    let with = |root: DiffRoot| PathRoot {
        root,
        anchors: anchors.clone(),
    };
    let Some(root) = diff_root else {
        let Ok(ws) = canonical_ws else {
            return Ok(with(DiffRoot::Workspace));
        };
        return Ok(with(
            ws.ancestors()
                .find(|dir| cx.exists(&dir.join(".git")))
                .and_then(|top| ws.strip_prefix(top).ok())
                .map_or(DiffRoot::Workspace, |rel| DiffRoot::below(rel, false)),
        ));
    };
    // Checked first, so a lexical containment cannot pass a missing root.
    cx.touch(Path::new(root));
    match cx.is_dir(Path::new(root)) {
        Ok(true) => {}
        Ok(false) => {
            return Err(format!(
                "al-sem: {command}: --diff-root '{root}' is not a folder"
            ));
        }
        Err(e) => return Err(format!("al-sem: {command}: --diff-root '{root}': {e}")),
    }
    // A workspace that does not resolve is left to the load, which reports it
    // (exit 1) however it is spelled, as in auto mode.
    let Ok(ws) = canonical_ws else {
        return Ok(with(DiffRoot::Workspace));
    };
    let lexical = cx
        .absolute(Path::new(workspace))
        .ok()
        .zip(cx.absolute(Path::new(root)).ok())
        .and_then(|(ws, r)| ws.strip_prefix(&r).ok().map(Path::to_path_buf))
        .filter(|rel| {
            !rel.components()
                .any(|c| c == std::path::Component::ParentDir)
        });
    let rel = match lexical {
        Some(rel) => rel,
        None => {
            let r = cx
                .canonicalize(Path::new(root))
                .map_err(|e| format!("al-sem: {command}: --diff-root '{root}': {e}"))?;
            ws.strip_prefix(&r).map(Path::to_path_buf).map_err(|_| {
                format!(
                    "al-sem: {command}: workspace '{workspace}' is not inside --diff-root '{root}'"
                )
            })?
        }
    };
    Ok(with(DiffRoot::below(&rel, true)))
}

fn plan_digest(d: DigestCli, cx: &PlanCx) -> Planned {
    // Reject --order (CONFIG_ERROR — a not-ported flag rejected cleanly rather than silently ignored)
    if d.order {
        return failed(ORDER_REJECTION, exit::CONFIG_ERROR, 1);
    }

    // Validate --format. al-sem (cli/index.ts:578) writes this exact message and
    // exits 1 (FINDINGS), NOT CONFIG_ERROR (3) — the digest format check is at the
    // CLI layer, distinct from analyze's enum-flag CONFIG_ERROR exits (#4).
    const VALID_DIGEST_FORMATS: &[&str] = &["json", "human"];
    if !VALID_DIGEST_FORMATS.contains(&d.format.as_str()) {
        return failed(
            format!(
                "al-sem digest: invalid --format '{}'. Expected: json | human",
                d.format
            ),
            1,
            1,
        );
    }

    // W2-2 (design §5): `--schema 2` is the 2.x document, which has no folds
    // or caps to set; any other schema is unknown. Usage errors: exit 2.
    let render = match d.schema {
        None | Some(3) | Some(4) | Some(5) => al_sem::engine::l5::digest_v3::DigestRender {
            schema2: false,
            schema3: d.schema == Some(3),
            schema4: d.schema == Some(4),
            detail: d.detail,
            // Round-2 G35: compact by default for 5.0.0 only.
            compact: d.compact.unwrap_or(matches!(d.schema, None | Some(5))),
            max_paths: d.max_paths,
            surface: d.surface,
        },
        Some(2)
            if d.detail
                || d.compact == Some(true)
                || d.max_paths.is_some()
                || !d.writes_table.is_empty() =>
        {
            return failed(
                "al-sem digest: --schema 2 takes no --detail, --max-paths or --compact \
                 (the 2.x document has no folds or caps)",
                2,
                1,
            );
        }
        Some(2) => al_sem::engine::l5::digest_v3::DigestRender {
            surface: d.surface,
            ..al_sem::engine::l5::digest_v3::DigestRender::schema2()
        },
        Some(n) => {
            return failed(
                format!("al-sem digest: unknown --schema {n}. Expected: 2, 3, 4 or 5"),
                2,
                1,
            );
        }
    };

    // Resolve the --changed alias FIRST, once: the diff decision below and the
    // diff-root decision both use this one answer (#77).
    let inputs = DigestInputs::of(&d);
    let (has_diff, reads_paths) = (inputs.has_diff(), inputs.reads_paths());
    let DigestInputs {
        files: file_inputs,
        routines: routine_inputs,
        diff: diff_arg,
    } = inputs;

    // No-input check (cli/digest.ts:138): emit the exact CLI message + exit 1.
    // Done at the CLI layer BEFORE the pipeline so the user sees the --changed-files
    // wording (the pipeline's own message is the internal run-digest-pipeline one).
    let has_files = !file_inputs.is_empty();
    let has_routines = !routine_inputs.is_empty();
    // Before the no-input check: a `--diff-root` with no path to read is a flag
    // misuse (exit 3).
    if d.diff_root.is_some() && !reads_paths {
        return failed(
            "al-sem: digest: --diff-root needs a diff or file inputs (--diff, --file or --changed)",
            exit::CONFIG_ERROR,
            1,
        );
    }
    if !has_files && !has_routines && !has_diff {
        return failed(
            "digest: at least one of --changed-files, --changed-routines, --diff, or --changed is required",
            1,
            1,
        );
    }

    // Read diff input
    let diff_text: Option<String> = match diff_arg.as_deref() {
        None => None,
        Some("-") => match cx.stdin_text() {
            Some(text) => Some(text.to_string()),
            None => {
                return failed(
                    "al-sem: digest: failed to read diff from stdin",
                    exit::CONFIG_ERROR,
                    1,
                );
            }
        },
        Some(path) => match FileInput::read_with(path.into(), &|p| cx.read(p)).text() {
            Ok(s) => Some(s.to_string()),
            Err(e) => {
                return failed(
                    format!("al-sem: digest: could not read diff file '{path}': {e}"),
                    exit::CONFIG_ERROR,
                    1,
                );
            }
        },
    };

    // Decided by the caller ([`decide`]; a batch worker gets its parent's).
    let diff_root = match decided_root(cx, reads_paths) {
        Ok(r) => r,
        Err(line) => return failed(line, exit::CONFIG_ERROR, 1),
    };

    let changed_files = if file_inputs.is_empty() {
        None
    } else {
        Some(file_inputs)
    };
    let changed_routines = if routine_inputs.is_empty() {
        None
    } else {
        Some(routine_inputs)
    };

    ready(
        &d.workspace.clone(),
        FINGERPRINT_ROWS,
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (d, inputs, version) = hold(slot, (d, inputs, version));
            let req = DigestRequest {
                inputs,
                changed_files,
                changed_routines,
                diff_text,
                alsem_ver: version,
                deterministic: d.deterministic,
                single_app: d.single_app,
                tests: d.tests,
                include_reads: d.include_reads,
                diff_root,
            };
            Box::new(
                DigestJob::new(req, d.format == "human", d.out.as_deref())
                    .with_render(render)
                    .with_writes_tables(d.writes_table.clone()),
            )
        },
    )
}

// ── prove command ───────────────────────────────────────────────────────────

fn plan_prove(p: ProveCli) -> Planned {
    // Validate --format
    const VALID_PROVE_FORMATS: &[&str] = &["json", "human"];
    if !VALID_PROVE_FORMATS.contains(&p.format.as_str()) {
        return failed(
            format!(
                "al-sem prove: invalid --format '{}'. Expected: json | human",
                p.format
            ),
            1,
            1,
        );
    }

    // Validate question early (mirrors prove.ts exit 1 for unknown question)
    if !is_question(&p.question) {
        let valid: Vec<&str> = question_ids().to_vec();
        return failed(
            format!(
                "prove: unknown question '{}'\nValid questions:\n{}",
                p.question,
                valid
                    .iter()
                    .map(|q| format!("  {q}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            1,
            1,
        );
    }
    let callers =
        al_sem::engine::l5::callers_context::CallersQuestion::parse(&p.question).is_some();
    // The callers' context questions walk the cross-app program's sited graph:
    // the workspace's callers include dependency code raising its events.
    if callers && p.single_app {
        return failed(
            format!(
                "prove: '{}' is a callers' context question; it walks the cross-app program \
                 and does not take --single-app",
                p.question
            ),
            1,
            1,
        );
    }
    if p.no_dependents && !callers {
        return failed(
            "prove: --no-dependents goes with a callers' context question \
             (callers-have-pending-writes, callers-intercept-errors, \
             callers-may-run-noninteractive)"
                .to_string(),
            1,
            1,
        );
    }
    // Agent-tasks E1: the filters, and which question each goes with.
    // ENG-165: commit-between takes its two sites instead.
    let between = p.question == al_sem::engine::l5::prove::COMMIT_BETWEEN;
    if !between && (p.after.is_some() || p.before.is_some()) {
        return failed(
            "prove: --after and --before go with commit-between".to_string(),
            1,
            1,
        );
    }
    let slice = if between {
        let others =
            p.match_text.is_some() || p.site.is_some() || p.op.is_some() || p.table.is_some();
        match al_sem::engine::l5::prove_slice::SliceRequest::commit_between(
            p.after.as_deref(),
            p.before.as_deref(),
            others,
            p.routes,
        ) {
            Ok(s) => Some(s),
            Err(e) => return failed(e, 1, 1),
        }
    } else {
        match al_sem::engine::l5::prove_slice::SliceRequest::of(
            &p.question,
            p.match_text.as_deref(),
            p.site.as_deref(),
            p.op.as_deref(),
            p.table.as_deref(),
            p.routes,
        ) {
            Ok(s) => s,
            Err(e) => return failed(e, 1, 1),
        }
    };

    ready(
        &p.workspace.clone(),
        FINGERPRINT_ROWS,
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (p, inputs, version) = hold(slot, (p, inputs, version));
            let slice = slice.clone();
            Box::new(ProveJob {
                detectors: al_sem::engine::l5::detectors::default_detectors(),
                inputs,
                routine_selector: &p.routine,
                question_text: &p.question,
                alsem_ver: version,
                deterministic: p.deterministic,
                single_app: p.single_app,
                closed_world: p.closed_world,
                assume_no_dependents: p.no_dependents,
                human: p.format == "human",
                detail: p.detail,
                out: p.out.as_deref(),
                slice,
                surface: p.surface,
            })
        },
    )
}

// ── explain command ─────────────────────────────────────────────────────────

/// `alsem explain` (intent-evidence spec §4.4). Usage errors, before the
/// workspace is read: a bad `--format` exits 1 (as digest's and prove's do);
/// no mode exits 1 (as digest with no input); two modes, `--table` without
/// `--field` (or the reverse), and `--diff-root` without `--diff` are flag
/// misuse, exit 3; an unreadable diff exits 3 (digest's). The job then exits
/// 0 with an answer and 2 when nothing resolved.
fn plan_explain(e: ExplainCli, cx: &PlanCx) -> Planned {
    use al_sem::engine::l5::explain::{ExplainJob, ExplainMode, ExplainRequest};
    const VALID_EXPLAIN_FORMATS: &[&str] = &["human", "json"];
    if !VALID_EXPLAIN_FORMATS.contains(&e.format.as_str()) {
        return failed(
            format!(
                "al-sem explain: invalid --format '{}'. Expected: human | json",
                e.format
            ),
            1,
            1,
        );
    }
    if e.table.is_some() != e.field.is_some() {
        return failed(
            "al-sem: explain: --table and --field go together",
            exit::CONFIG_ERROR,
            1,
        );
    }
    let modes = [!e.routine.is_empty(), e.diff.is_some(), e.table.is_some()]
        .iter()
        .filter(|m| **m)
        .count();
    if modes > 1 {
        return failed(
            "al-sem: explain: give one of --routine, --diff, or --table with --field",
            exit::CONFIG_ERROR,
            1,
        );
    }
    if e.diff_root.is_some() && e.diff.is_none() {
        return failed(
            "al-sem: explain: --diff-root needs --diff",
            exit::CONFIG_ERROR,
            1,
        );
    }
    // The callers' walk reads the cross-app program's sited graph.
    if e.callers_context && e.single_app {
        return failed(
            "al-sem: explain: --callers-context walks the cross-app program and does not take \
             --single-app",
            exit::CONFIG_ERROR,
            1,
        );
    }
    if e.emit_policy {
        return plan_emit_policy(e);
    }
    let mode = if !e.routine.is_empty() {
        ExplainMode::Routines(e.routine.clone())
    } else if let Some(diff) = &e.diff {
        let text = match diff.as_str() {
            "-" => match cx.stdin_text() {
                Some(text) => text.to_string(),
                None => {
                    return failed(
                        "al-sem: explain: failed to read diff from stdin",
                        exit::CONFIG_ERROR,
                        1,
                    );
                }
            },
            path => match FileInput::read_with(path.into(), &|p| cx.read(p)).text() {
                Ok(s) => s.to_string(),
                Err(err) => {
                    return failed(
                        format!("al-sem: explain: could not read diff file '{path}': {err}"),
                        exit::CONFIG_ERROR,
                        1,
                    );
                }
            },
        };
        // Decided by the caller ([`decide`]; a batch worker gets its parent's).
        let root = match decided_root(cx, true) {
            Ok(r) => r,
            Err(line) => return failed(line, exit::CONFIG_ERROR, 1),
        };
        ExplainMode::Diff { text, root }
    } else if let (Some(table), Some(field)) = (&e.table, &e.field) {
        ExplainMode::Field {
            table: table.clone(),
            field: field.clone(),
        }
    } else {
        return failed(
            "explain: one of --routine, --diff, or --table with --field is required",
            1,
            1,
        );
    };
    ready(
        &e.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let (e, inputs) = hold(slot, (e, inputs));
            let req = ExplainRequest {
                inputs,
                mode,
                single_app: e.single_app,
            };
            Box::new(
                ExplainJob::new(req, e.format == "human", e.out.as_deref())
                    .with_render(e.detail, e.max_paths)
                    .with_show_source(e.show_source)
                    .with_writes_tables(e.writes_table.clone())
                    .with_callers_context(e.callers_context)
                    .with_surface(e.surface),
            )
        },
    )
}

/// `alsem explain --emit-policy` (rules-to-policy spec §2.5): with
/// `--table/--field` that field, alone every field. `--routine` / `--diff`
/// with it, and a `--format` other than the default (the output is always
/// YAML), are flag misuse (exit 3). The job exits 0 with a document and 2
/// for an unknown table or field.
fn plan_emit_policy(e: ExplainCli) -> Planned {
    use al_sem::engine::l5::emit_policy::{EmitPolicyJob, EmitPolicyRequest, EmitScope};
    if !e.routine.is_empty() || e.diff.is_some() {
        return failed(
            "al-sem: explain: --emit-policy goes with --table/--field or alone, not with \
             --routine or --diff",
            exit::CONFIG_ERROR,
            1,
        );
    }
    if e.format != "human" {
        return failed(
            "al-sem: explain: --emit-policy writes YAML; --format does not apply",
            exit::CONFIG_ERROR,
            1,
        );
    }
    let scope = match (&e.table, &e.field) {
        (Some(table), Some(field)) => EmitScope::Field {
            table: table.clone(),
            field: field.clone(),
        },
        _ => EmitScope::Workspace,
    };
    ready(
        &e.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let (e, inputs) = hold(slot, (e, inputs));
            let req = EmitPolicyRequest {
                inputs,
                scope,
                single_app: e.single_app,
            };
            Box::new(EmitPolicyJob::new(req, e.out.as_deref()))
        },
    )
}

// ── fingerprint command ─────────────────────────────────────────────────────

/// _specifiedFlags (index.ts:434-439).
fn fingerprint_flags(f: &FingerprintCli) -> SpecifiedFlags {
    SpecifiedFlags {
        roots: f.roots.is_some(),
        routine_selectors: !f.routine.is_empty(),
        include_inherited: f.no_include_inherited,
        witness: f.witness.is_some() && f.witness.as_deref() != Some("3"),
    }
}

fn plan_fingerprint(f: FingerprintCli) -> Planned {
    // Parse --shard mode (primary-only | all). Invalid value → exit 1.
    let shard_mode: Option<ShardMode> = match f.shard.as_deref() {
        None => None,
        Some("primary-only") => Some(ShardMode::PrimaryOnly),
        Some("all") => Some(ShardMode::All),
        Some(other) => {
            return failed(
                format!("unknown --shard mode '{other}'; valid: primary-only, all"),
                1,
                1,
            );
        }
    };

    let specified = fingerprint_flags(&f);

    // defaultFormat (fingerprint.ts:140) + rejectIllegalCombos (fingerprint.ts:110).
    let format = match default_format(f.format.as_deref(), shard_mode.is_some(), f.inventory_only) {
        Ok(fmt) => fmt,
        Err(msg) => return failed(msg, 1, 1),
    };
    if let Err(msg) = reject_illegal_combos(specified, &format, shard_mode.is_some()) {
        return failed(msg, 1, 1);
    }

    // Validate --verbosity (compact | full).
    if !matches!(f.verbosity.as_str(), "compact" | "full") {
        return failed(
            format!(
                "unknown --verbosity '{}'; valid: compact, full",
                f.verbosity
            ),
            1,
            1,
        );
    }

    // normalizeWitness (fingerprint.ts:82): None→3, false/all, 0..256, >256 → exit 1.
    let witness_limit = match normalize_witness(f.witness.as_deref()) {
        Ok(wl) => Some(wl),
        Err(msg) => return failed(msg, 1, 1),
    };

    // validateRoots (fingerprint.ts:67): split on commas, each must be a RootKind.
    let roots: Option<std::collections::BTreeSet<String>> = match &f.roots {
        None => None,
        Some(raw) => {
            let values: Vec<String> = raw
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            match validate_roots(&values) {
                Ok(vs) => {
                    if vs.is_empty() {
                        None
                    } else {
                        Some(vs.into_iter().collect())
                    }
                }
                Err(msg) => return failed(msg, 1, 1),
            }
        }
    };

    let is_query_requested = specified.is_query_requested();
    // A usage error is found before the workspace is read (final panel r1).
    if let Err(msg) = reject_inventory_only_combos(
        f.inventory_only,
        shard_mode.is_some(),
        &format,
        is_query_requested,
    ) {
        return failed(msg, 1, 1);
    }
    // Before the workspace is read too: a job with no view, which holds no
    // read and names no shard directory (#277 final r1 FR-2, FR-11).
    if let Err(output) = reject_shard_without_out(shard_mode.is_some(), f.out.as_deref()) {
        return Planned::Failed(Failed {
            output,
            write_failure_exit: 1,
        });
    }
    ready(
        &f.workspace.clone(),
        FINGERPRINT_ROWS,
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (f, inputs, version) = hold(slot, (f, inputs, version));
            let opts = FingerprintOptions {
                inputs,
                driver_version: version,
                format,
                out: f.out.as_deref(),
                shard: shard_mode,
                witness_limit,
                roots,
                routine_selectors: f.routine.clone(),
                // includeInherited default true; --no-include-inherited → direct-only.
                include_inherited: !f.no_include_inherited,
                is_query_requested,
                deterministic: f.deterministic,
                strict: f.strict,
                verbosity: &f.verbosity,
                inventory_only: f.inventory_only,
                no_roots_config: f.no_roots_config,
                single_app: f.single_app,
            };

            Box::new(FingerprintJob::new(opts).expect("--shard without --out failed validation"))
        },
    )
}

// ── events fanout command ───────────────────────────────────────────────────

fn plan_events_fanout(f: EventsFanoutCli) -> Planned {
    const VALID_FORMATS: &[&str] = &["human", "json"];
    if !VALID_FORMATS.contains(&f.format.as_str()) {
        return failed(
            format!("al-sem events fanout: invalid --format '{}'", f.format),
            1,
            1,
        );
    }

    const VALID_COVERAGE: &[&str] = &["warn", "strict", "ignore"];
    if !VALID_COVERAGE.contains(&f.coverage_policy.as_str()) {
        return failed(
            format!(
                "al-sem events fanout: invalid --coverage-policy '{}'",
                f.coverage_policy
            ),
            1,
            1,
        );
    }

    let scope = match f.scope.as_str() {
        "primary" => EventScope::Primary,
        "all" => EventScope::All,
        other => {
            return failed(
                format!("al-sem events fanout: invalid --scope '{other}'. Expected: primary | all"),
                1,
                1,
            );
        }
    };

    ready(
        &f.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (f, inputs, version) = hold(slot, (f, inputs, version));
            let opts = EventsFanoutOptions {
                inputs,
                format: &f.format,
                scope,
                coverage_policy: &f.coverage_policy,
                driver_version: version,
                deterministic: f.deterministic,
                strict: f.strict,
                single_app: f.single_app,
            };
            Box::new(EventsJob::fanout(opts, f.out.as_deref()))
        },
    )
}

// ── events table command (ENG-167) ──────────────────────────────────────────

fn plan_events_table(t: EventsTableCli) -> Planned {
    if !["human", "json"].contains(&t.format.as_str()) {
        return failed(
            format!("al-sem events table: invalid --format '{}'", t.format),
            1,
            1,
        );
    }
    ready(
        &t.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let (t, inputs) = hold(slot, (t, inputs));
            Box::new(EventsTableJob::new(
                EventsTableRequest {
                    inputs,
                    tables: t.table.clone(),
                    format: &t.format,
                    single_app: t.single_app,
                    census: t.census,
                },
                t.out.as_deref(),
            ))
        },
    )
}

// ── events contract command (ENG-254) ───────────────────────────────────────

fn plan_events_contract(c: EventsContractCli) -> Planned {
    if !["human", "json"].contains(&c.format.as_str()) {
        return failed(
            format!("al-sem events contract: invalid --format '{}'", c.format),
            1,
            1,
        );
    }
    ready(
        &c.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let (c, inputs) = hold(slot, (c, inputs));
            Box::new(EventsContractJob::new(
                EventsContractRequest {
                    inputs,
                    events: c.event.clone(),
                    format: &c.format,
                    single_app: c.single_app,
                },
                c.out.as_deref(),
            ))
        },
    )
}

// ── events chains command ───────────────────────────────────────────────────

fn plan_events_chains(c: EventsChainsCli) -> Planned {
    const VALID_FORMATS: &[&str] = &["human", "json"];
    if !VALID_FORMATS.contains(&c.format.as_str()) {
        return failed(
            format!("al-sem events chains: invalid --format '{}'", c.format),
            1,
            1,
        );
    }

    const VALID_COVERAGE: &[&str] = &["warn", "strict", "ignore"];
    if !VALID_COVERAGE.contains(&c.coverage_policy.as_str()) {
        return failed(
            format!(
                "al-sem events chains: invalid --coverage-policy '{}'",
                c.coverage_policy
            ),
            1,
            1,
        );
    }

    let scope = match c.scope.as_str() {
        "primary" => EventScope::Primary,
        "all" => EventScope::All,
        other => {
            return failed(
                format!("al-sem events chains: invalid --scope '{other}'. Expected: primary | all"),
                1,
                1,
            );
        }
    };

    if let Some(md) = c.max_depth
        && md > 256
    {
        return failed("al-sem events chains: --max-depth must be in 0..256", 1, 1);
    }

    ready(
        &c.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let version = inputs.get().driver_version.clone();
            let (c, inputs, version) = hold(slot, (c, inputs, version));
            let opts = EventsChainsOptions {
                inputs,
                format: &c.format,
                scope,
                coverage_policy: &c.coverage_policy,
                max_depth: c.max_depth,
                max_nodes: c.max_nodes,
                driver_version: version,
                deterministic: c.deterministic,
                strict: c.strict,
                single_app: c.single_app,
            };
            Box::new(EventsJob::chains(opts, c.out.as_deref()))
        },
    )
}

// ── cache prune command ─────────────────────────────────────────────────────

fn run_cache_prune_cmd(c: CachePruneCli) -> ExitCode {
    // TLS-120: prune deletes files it does not recognise, so it never runs in a cache folder
    // of the engine (a mapped text entry would be unlinked under its readers). The folder is
    // resolved once (the override, else the default), and that same folder is checked and
    // pruned (sol r1: a default `~/.al-sem/cache` that links to, or is, a cache folder).
    let dir = al_sem::engine::gate::cache_prune::resolve_cache_dir(c.dep_cache_dir.as_deref());
    let why = match al_sem::engine::batch::cache_guard::refuses_dir(std::path::Path::new(&dir)) {
        Ok(None) => None,
        Ok(Some(why)) => Some(why.to_string()),
        Err(e) => Some(e.to_string()),
    };
    if let Some(why) = why {
        let _ = al_sem::engine::batch::output::write_stderr(
            format!("al-sem: cache prune: refused: {dir}: {why} (TLS-120)\n").as_bytes(),
        );
        return ExitCode::from(1);
    }
    let result = prune_cache(Some(&dir), c.dry_run);
    let report = format_prune_report(&result, c.dry_run);
    match write_stdout(report, 1) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

/// Resolve `--format auto` (or omitted) to a concrete `OutputFormat`.
/// Non-TTY stdout → `Json`; TTY stdout → `Terminal`; a batch job → `Json`
/// whatever the process's stdout is (A12.3; #277 final r1 FR-1).
/// This is the testable contract (corpus differentials always pipe → non-TTY → json).
fn resolve_auto_format(format_str: &str, in_batch: bool) -> OutputFormat {
    match format_str {
        "auto" if !in_batch && stdout_is_terminal() => OutputFormat::Terminal,
        "auto" => OutputFormat::Json,
        "sarif" => OutputFormat::Sarif,
        "pr-summary" => OutputFormat::PrSummary,
        "terminal" => OutputFormat::Terminal,
        "json" => OutputFormat::Json,
        "html" => OutputFormat::Html,
        // Unknown values are caught before this call; return Json as a safe fallback.
        _ => OutputFormat::Json,
    }
}

/// Whether stdout is a terminal. Test seam, debug builds only:
/// `ALSEM_TEST_STDOUT_IS_TERMINAL` makes it one without a pty (#277 final
/// r1 FR-1, `batch_auto_format_is_json_on_a_terminal`).
fn stdout_is_terminal() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("ALSEM_TEST_STDOUT_IS_TERMINAL").is_some() {
        return true;
    }
    std::io::stdout().is_terminal()
}

fn plan_analyze(a: AnalyzeCli, in_batch: bool) -> Planned {
    // --- enum-flag validation (mirrors the al-sem CLI's CONFIG_ERROR exits) ---
    if let Some(sev) = &a.min_severity
        && !SEVERITY_VALUES.contains(&sev.as_str())
    {
        return failed(
            format!(
                "al-sem: invalid --min-severity '{sev}'. Expected one of: {}",
                SEVERITY_VALUES.join(", ")
            ),
            exit::CONFIG_ERROR,
            exit::ANALYSIS_FAILURE,
        );
    }

    let scope = match a.scope.as_str() {
        "primary" => Scope::Primary,
        "all" => Scope::All,
        other => {
            return failed(
                format!("al-sem: invalid --scope '{other}'. Expected one of: primary, all"),
                exit::CONFIG_ERROR,
                exit::ANALYSIS_FAILURE,
            );
        }
    };

    // --- validate --format (accept auto + all concrete values) ---
    const VALID_FORMATS: &[&str] = &["auto", "sarif", "pr-summary", "terminal", "json", "html"];
    if !VALID_FORMATS.contains(&a.format.as_str()) {
        return failed(
            format!(
                "al-sem: unsupported --format '{}'. Supported: {} (known presets: {})",
                a.format,
                VALID_FORMATS.join(", "),
                preset_names().join(", ")
            ),
            exit::CONFIG_ERROR,
            exit::ANALYSIS_FAILURE,
        );
    }
    let format = resolve_auto_format(&a.format, in_batch);

    // --- validate --group-by ---
    let group_by = if let Some(ref g) = a.group_by {
        if !GROUP_BY_VALUES.contains(&g.as_str()) {
            return failed(
                format!(
                    "al-sem: invalid --group-by '{g}'. Expected one of: {}",
                    GROUP_BY_VALUES.join(", ")
                ),
                exit::CONFIG_ERROR,
                exit::ANALYSIS_FAILURE,
            );
        }
        Some(g.clone())
    } else {
        None
    };

    // --- validate --fail-on (CONFIG_ERROR on a bad value, mirroring al-sem parseFailOn). ---
    let fail_on = match &a.fail_on {
        Some(s) => match parse_fail_on(s) {
            Ok(sev) => Some(sev),
            Err(msg) => {
                return failed(
                    format!("al-sem: {msg}"),
                    exit::CONFIG_ERROR,
                    exit::ANALYSIS_FAILURE,
                );
            }
        },
        None => None,
    };

    // --- validate --focus (ENG-168): an unknown value names the known ones. ---
    let focus = match a.focus.as_deref().map(parse_focus).transpose() {
        Ok(focus) => focus,
        Err(msg) => {
            return failed(
                format!("al-sem: {msg}"),
                exit::CONFIG_ERROR,
                exit::ANALYSIS_FAILURE,
            );
        }
    };

    let args = AnalyzeArgs {
        workspace: a.workspace,
        min_severity: a.min_severity,
        detector: a.detector,
        preset: a.preset,
        scope,
        limit: a.limit,
        format,
        sarif_version_override: a.sarif_version_override,
        fail_on,
        require_dependencies: a.require_dependencies,
        baseline: a.baseline,
        update_baseline: a.update_baseline,
        disable_inline_suppression: false,
        group_by,
        deterministic: a.deterministic,
        with_evidence: a.with_evidence,
        single_app: a.single_app,
        focus,
    };

    // The refused `--focus` combinations, before any analysis or write; the
    // same check `AnalyzeJob::new` runs for the direct entry.
    if let Err(msg) = check_focus_conflicts(
        args.focus.as_deref(),
        args.update_baseline,
        args.fail_on.as_deref(),
    ) {
        return failed(
            format!("al-sem: {msg}"),
            exit::CONFIG_ERROR,
            exit::ANALYSIS_FAILURE,
        );
    }

    // `default_version` is the engine's default (unpinned) SARIF `driver.version`.
    // The differential always pins via `--sarif-version-override gate-sarif-v1`;
    // this is only the fallback for a real, unpinned invocation.
    // A bad `--preset` / `--detector`, or a `--fail-on` none of them can reach, is a
    // usage error found before the workspace is read (`run_analyze_with_exit`
    // resolves the set again).
    if let Err(msg) = resolve_analyze_detectors(args.preset.as_deref(), args.detector.as_deref())
        .and_then(|detectors| check_fail_on(&args, &detectors))
    {
        return failed(
            format!("al-sem: {msg}"),
            exit::CONFIG_ERROR,
            exit::ANALYSIS_FAILURE,
        );
    }
    ready(
        &args.workspace.clone(),
        WorkspaceNeeds::default(),
        move |slot, inputs| {
            let request = args.read_request();
            let version = inputs.get().driver_version.clone();
            let (args, inputs, request, version) = hold(slot, (args, inputs, request, version));
            // The focus conflicts and the detector set were checked above; what
            // is left is an update's baseline that cannot be read (TLS-106):
            // exit 2, nothing written.
            match AnalyzeJob::new(inputs, request, args, version) {
                Ok(job) => Box::new(job),
                Err(msg) => Box::new(Failed {
                    output: JobOutput::lines(&[format!("al-sem: {msg}")], exit::ANALYSIS_FAILURE),
                    write_failure_exit: exit::ANALYSIS_FAILURE,
                }),
            }
        },
    )
}

// ── the engine child and its stage-2 front end (context-server stage 2) ─────

/// `alsem engine-host` (the child), `alsem engine-ask` (a front end of one
/// ask) and `alsem mcp`. The child keeps a resident session
/// (`al_sem::engine::resident`) and answers each `session/ask` in the
/// design's order (§4.3): **decode** the argv (clap), check the front end's
/// mandatory decisions, **validate** through the CLI's own planning with no
/// workspace bound (a planning failure answers its CLI text and exit, 3
/// included, `revision: null`, and reads nothing), enforce the session's
/// workspace and universe, **pin** a revision by the ask's freshness mode,
/// plan again **bound** to the pinned read, and answer off the revision
/// (explain, prove, digest, query) or through the one-shot job path over
/// its read (every other command). A semantic build failure is the job's
/// own CLI answer (`view_failed`); infrastructure failures are
/// `kind: "failed"`.
mod engine {
    use super::*;
    use al_sem::engine::batch::plan_cx::ProcessFs;
    use al_sem::engine::host::child::{AskCx, Engine, protocol_stdout, serve_with};
    use al_sem::engine::host::front::{EngineFront, FrontConfig};
    use al_sem::engine::host::{AskParams, ChildStatus, Decisions, OpenParams, Universe};
    use al_sem::engine::resident::budget::{Budget, Case, Estimates, ProcMeter};
    use al_sem::engine::resident::revision::{SERVED_COMMANDS, answer_failed_build};
    use al_sem::engine::resident::session::{Built, PinError, Pinned, ResidentSession};
    use al_sem::engine::resident::store::{Control, PrepareError, Stop};
    /// Asks this engine answered on the one-shot job path (a model of the
    /// ask's own), not off the resident revision: `session/status`'s
    /// `fills.oneShot`, so a test can pin that a served command builds none.
    static ONE_SHOT_ANSWERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    use al_sem::wire::{
        Answer, FailedOutcome, Outcome, Stderr, Stdout, Timing, WireError, WorkDone, clamp_inline,
        cli_outcome,
    };
    use std::io::Write as _;
    use std::time::Instant;

    /// `alsem engine-host`: serve the engine protocol on stdin/stdout until
    /// the front end shuts the session down or closes stdin.
    pub(super) fn run_engine_host(h: EngineHostCli) -> ExitCode {
        // The resident child frees each revision's model and artifacts on the
        // next refresh: hand freed large blocks back to the OS, so the RSS
        // does not keep the freed memory inside pages a live block holds;
        // under `--low-mem` also turn transparent huge pages off, so the
        // kernel does not fill them back in (slower, less memory:
        // `al_sem::release_alloc`). `ALSEM_RELEASE_MIN` (bytes, 0 = both off)
        // overrides the threshold, for measurement.
        al_sem::release_alloc::set_resident(
            std::env::var("ALSEM_RELEASE_MIN")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(al_sem::release_alloc::RELEASE_MIN),
            h.low_mem,
        );
        let memory_budget = match h
            .memory_budget
            .as_deref()
            .map(al_sem::engine::resident::budget::parse_bytes)
            .transpose()
        {
            Ok(b) => b,
            Err(e) => return usage(format!("al-sem: engine-host: --memory-budget: {e}")),
        };
        let out = match protocol_stdout() {
            Ok(out) => out,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "al-sem: engine-host: {e}");
                return ExitCode::from(1);
            }
        };
        let idle_timeout =
            (h.idle_timeout > 0).then(|| std::time::Duration::from_secs(h.idle_timeout));
        let engine = HostEngine {
            memory_budget,
            low_mem: h.low_mem,
            graph: h.graph,
            idle_timeout_secs: idle_timeout.map(|d| d.as_secs()),
            estimate_per_al_byte: h.estimate_per_al_byte,
            estimate_floor: h.estimate_floor,
            ..HostEngine::default()
        };
        #[cfg(any(feature = "engine-test-hooks", debug_assertions))]
        let engine = {
            use al_sem::engine::host::test_hooks::{Hook, SleepOnDrop, from_env};
            let slow_drop = match from_env() {
                Some(Hook::SlowDrop(ms)) => Some(SleepOnDrop(std::time::Duration::from_millis(ms))),
                _ => None,
            };
            let engine = HostEngine {
                _slow_drop: slow_drop,
                ..engine
            };
            // TLS-183: the test reads this line to know the engine really holds the slow value.
            if engine._slow_drop.is_some() {
                let _ = writeln!(std::io::stderr(), "al-sem: engine-host: slow-drop armed");
            }
            engine
        };
        let mut config = al_sem::engine::host::child::ServeConfig {
            idle_timeout,
            stderr_marks: true,
            ..Default::default()
        };
        if let Some(ms) = h.idle_grace_ms {
            config.idle_grace = std::time::Duration::from_millis(ms);
        }
        let stdin = std::io::BufReader::new(std::io::stdin());
        let served = serve_with(&engine, stdin, std::io::BufWriter::new(out), config);
        // TLS-167: leaked on purpose. Freeing a big resident model takes seconds (~8 s for
        // 4.7 GB on CDO) that the OS would spend at exit anyway; dropping it here delayed
        // `main`'s exit work (the IR cache report's end line, the trace's peaks and flush) past
        // the front end's shutdown deadline, which then killed the child. Every exit of `serve`
        // returns through here: shutdown, end of input (a closed or gone parent), idle exit, an
        // error. The child's output folder needs no drop (the front end owns and removes it).
        std::mem::forget(engine);
        match served {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "al-sem: engine-host: {e}");
                ExitCode::from(1)
            }
        }
    }

    /// The open session: the workspace as `session/open` named it, its
    /// absolute spelling (the CLI's view-key rule), the universe, and the
    /// resident session.
    #[derive(Clone)]
    struct Open {
        workspace: PathBuf,
        absolute: PathBuf,
        universe: Universe,
        session: Arc<ResidentSession>,
        budget: Arc<Budget>,
    }

    /// The child's engine: the open session, its counters and its memory
    /// configuration (`--memory-budget`, the estimate's test overrides).
    #[derive(Default)]
    struct HostEngine {
        open: std::sync::Mutex<Option<Open>>,
        asks: std::sync::atomic::AtomicU64,
        memory_budget: Option<u64>,
        low_mem: bool,
        /// `--graph`: every revision builds the sited graph.
        graph: bool,
        idle_timeout_secs: Option<u64>,
        estimate_per_al_byte: Option<u64>,
        estimate_floor: Option<u64>,
        /// TLS-167's test hook (`slow-drop:<ms>`): a value as slow to free as
        /// a big resident model.
        #[cfg(any(feature = "engine-test-hooks", debug_assertions))]
        _slow_drop: Option<al_sem::engine::host::test_hooks::SleepOnDrop>,
    }

    impl HostEngine {
        fn session(&self) -> Option<Open> {
            self.open.lock().unwrap_or_else(|p| p.into_inner()).clone()
        }
    }

    impl Engine for HostEngine {
        fn open(&self, params: &OpenParams, instance: &str) -> Result<(), String> {
            if params.workspace.as_os_str().is_empty() {
                return Err("session/open names no workspace".into());
            }
            if !params.workspace.is_dir() {
                return Err(format!(
                    "session/open: workspace '{}' is not a folder",
                    params.workspace.display()
                ));
            }
            let absolute =
                std::path::absolute(&params.workspace).unwrap_or_else(|_| params.workspace.clone());
            let single = params.universe == Universe::SingleApp;
            let mut estimates = Estimates::new(single);
            if let Some(n) = self.estimate_per_al_byte {
                estimates.per_al_byte = n;
            }
            if let Some(n) = self.estimate_floor {
                estimates.floor = n;
            }
            let bytes = self.memory_budget.unwrap_or_else(|| {
                al_sem::engine::resident::budget::default_budget(single, self.low_mem)
            });
            let budget = Arc::new(Budget::new(bytes, Arc::new(ProcMeter), estimates));
            let session = if params.universe == Universe::Tests {
                // A test universe (agent-tasks §4.3): graph-only, every read
                // and observation with the descriptor's injected inputs.
                let Some(u) = &params.test_universe else {
                    return Err("session/open: universe tests names no test universe".into());
                };
                ResidentSession::graph_only(params.workspace.clone(), instance.to_string())
                    .with_injected(u.injected())
                    .with_universe_label(u.key())
            } else if params.universe == Universe::GraphOnly {
                ResidentSession::graph_only(params.workspace.clone(), instance.to_string())
            } else {
                ResidentSession::new(params.workspace.clone(), single, instance.to_string())
            };
            let session = session
                .with_low_mem(self.low_mem)
                .with_sited(self.graph)
                .with_budget(Arc::clone(&budget));
            // TLS-56: a test that needs a rewrite `fresh` misses (debug and
            // `engine-test-hooks` builds only).
            #[cfg(any(feature = "engine-test-hooks", debug_assertions))]
            let session = if al_sem::engine::host::test_hooks::from_env()
                == Some(al_sem::engine::host::test_hooks::Hook::StatWithoutCtime)
            {
                session.without_stat_ctime()
            } else {
                session
            };
            *self.open.lock().unwrap_or_else(|p| p.into_inner()) = Some(Open {
                workspace: params.workspace.clone(),
                absolute,
                universe: params.universe,
                session: Arc::new(session),
                budget,
            });
            Ok(())
        }

        fn ask(&self, id: &serde_json::Value, params: AskParams, cx: &AskCx<'_>) -> Answer {
            self.asks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(open) = self.session() else {
                return Answer::terminal(
                    id.clone(),
                    None,
                    FailedOutcome::Protocol,
                    "session/open first",
                    None,
                );
            };
            let mut answer = answer(id, params, &open, cx);
            answer.meta.universe = Some(open.universe.as_str().to_string());
            answer
        }

        fn descriptor(&self) -> serde_json::Value {
            self.session()
                .and_then(|o| o.session.descriptor())
                .and_then(|d| serde_json::to_value(d).ok())
                .unwrap_or(serde_json::Value::Null)
        }

        fn status(&self) -> ChildStatus {
            let open = self.session();
            let mut status = ChildStatus {
                pid: std::process::id(),
                asks: self.asks.load(std::sync::atomic::Ordering::Relaxed),
                idle_timeout_secs: self.idle_timeout_secs,
                low_mem: self.low_mem,
                ..ChildStatus::default()
            };
            if let Some(o) = open {
                status.memory = o
                    .session
                    .memory_status()
                    .and_then(|m| serde_json::to_value(m).ok());
                // The allocator's release of freed large blocks (see
                // `run_engine_host`): its threshold (0 = off) and what it
                // handed back so far.
                if let Some(serde_json::Value::Object(m)) = status.memory.as_mut() {
                    let (blocks, bytes) = al_sem::release_alloc::released();
                    m.insert(
                        "releaseFromBytes".into(),
                        al_sem::release_alloc::release_on_free().into(),
                    );
                    m.insert("releasedBlocks".into(), blocks.into());
                    m.insert("releasedBytes".into(), bytes.into());
                    m.insert(
                        "thpDisabled".into(),
                        al_sem::release_alloc::thp_disabled().into(),
                    );
                    // The published revision's artifacts by kind: entries
                    // and measured bytes (which kind the evictable part of
                    // the RSS is in).
                    if let Some(Built::Revision(r)) = o.session.published() {
                        let stored: serde_json::Map<String, serde_json::Value> = r
                            .stored_by_kind()
                            .into_iter()
                            .map(|(k, (n, b))| {
                                (k.to_string(), serde_json::json!({"entries": n, "bytes": b}))
                            })
                            .collect();
                        m.insert("stored".into(), stored.into());
                    }
                }
                let stats = o.session.stats();
                status.workspace = Some(o.workspace.clone());
                status.universe = Some(o.universe);
                status.workspace_reads = stats.builds + stats.discarded_builds;
                let published = o.session.published();
                status.revision = published.as_ref().and_then(Built::revision_id);
                if let Some(Built::Revision(r)) = &published {
                    let store = r.stats();
                    let (hit, miss, batches) = r.witness_counts();
                    status.fills = Some(serde_json::json!({
                        "byKind": r.fill_counts(),
                        "witness": { "hit": hit, "miss": miss, "batches": batches },
                        "answered": r.answered(),
                        "oneShot": ONE_SHOT_ANSWERS.load(std::sync::atomic::Ordering::Relaxed),
                        "fills": store.fills,
                        "joins": store.joins,
                        "discards": store.discards,
                        "evictions": store.evictions,
                        "failures": store.failures,
                    }));
                }
                let mut s = serde_json::to_value(&stats).unwrap_or_default();
                if let Some(r) = o.session.last_refresh() {
                    s["lastRefresh"] = serde_json::json!({
                        "changed": r.changed.len(),
                        "parsed": r.parsed,
                        "resolved": r.resolved,
                        "dependencyBodiesResolved": r.dependency_bodies_resolved,
                        "dependencyFilesResolved": r.dependency_files_resolved,
                        "wallMs": r.wall_ms,
                    });
                }
                status.session = Some(s);
            }
            status
        }

        fn notify_changed(&self, paths: &[PathBuf]) {
            if let Some(o) = self.session() {
                o.session.notify_changed(paths.iter().cloned());
            }
        }

        fn refresh(&self, cx: &AskCx<'_>) -> serde_json::Value {
            let Some(o) = self.session() else {
                return serde_json::json!({"revision": null, "error": "session/open first"});
            };
            let start = Instant::now();
            match o.session.pin_refresh(cx.stop) {
                Ok((p, built)) => {
                    // Whether this refresh built (agent-tasks design §2.3:
                    // `rebuilt` or `already-fresh`), its class and the
                    // workspace files it found changed.
                    let stats = o.session.stats();
                    let mut v = serde_json::json!({
                        "revision": p.built.revision_id(),
                        "waitedForBuildMs": p.waited_for_build_ms,
                        "wallMs": start.elapsed().as_millis() as u64,
                        "built": built,
                    });
                    if built {
                        v["class"] = serde_json::json!(stats.last_build_class);
                        v["changedFiles"] =
                            serde_json::json!(o.session.last_refresh().map(|r| r.changed.len()));
                    }
                    v
                }
                Err(e) => serde_json::json!({
                    "revision": null,
                    "error": match e {
                        PinError::Unstable(m) => m,
                        PinError::Stopped(_) => "stopped".to_string(),
                        PinError::Budget(r) => r.message(),
                    },
                }),
            }
        }
    }

    /// The argv decoded as the CLI decodes it, or the CLI's own answer to a
    /// line it does not run: clap's error (or help) text and exit, or a
    /// command the engine does not serve (exit 3, as a batch refuses it).
    fn decode(argv: &[String]) -> Result<Commands, JobOutput> {
        let cli =
            Cli::try_parse_from(std::iter::once("alsem").chain(argv.iter().map(String::as_str)))
                .map_err(|e| {
                    let text = e.to_string().into_bytes();
                    let exit = u8::try_from(e.exit_code()).unwrap_or(2);
                    let action = if e.use_stderr() {
                        WriteAction::Stderr(text)
                    } else {
                        WriteAction::Stdout(text)
                    };
                    JobOutput {
                        actions: vec![action],
                        exit,
                    }
                })?;
        match refused(&cli.command) {
            Some(name) => Err(JobOutput::lines(
                &[format!("al-sem: '{name}' cannot run in the engine")],
                exit::CONFIG_ERROR,
            )),
            None => Ok(cli.command),
        }
    }

    /// The decoded command with the front end's decisions applied, through
    /// the request's shipped reads (never the file system). `Err`: the ask
    /// reads paths but carries no decision for them (design §3: the child
    /// never decides).
    fn decided(
        command: Commands,
        ask: &AskParams,
        reads: &Arc<PlanReads>,
    ) -> Result<(Commands, PlanCx), String> {
        let mut command = command;
        let decisions = ask.decisions.clone().unwrap_or_default();
        let cx = PlanCx::new(reads);
        if let Commands::Digest(d) = &command
            && d.changed.is_some()
            && decisions.changed_is_file.is_none()
        {
            return Err("session/ask: `digest --changed` needs the front end's \
                        decisions.changedIsFile: the engine never probes the file system"
                .into());
        }
        pin_changed(&mut command, decisions.changed_is_file, &cx);
        let reads_paths = match &command {
            Commands::Digest(d) => DigestInputs::of(d).reads_paths(),
            Commands::Explain(e) => e.diff.is_some(),
            _ => false,
        };
        if reads_paths && decisions.diff_root.is_none() {
            return Err(
                "session/ask: the command reads changed paths; the front end must \
                        decide their diff root (decisions.diffRoot, the design's \
                        diffRootDecided): the engine never probes the file system"
                    .into(),
            );
        }
        let mut cx = cx;
        cx.diff_root_decided = decision_from_wire(decisions.diff_root, &decisions.path_anchors);
        Ok((command, cx))
    }

    /// One ask's answer (see the module doc for the order).
    fn answer(id: &serde_json::Value, ask: AskParams, open: &Open, cx: &AskCx<'_>) -> Answer {
        let start = Instant::now();
        let inline = clamp_inline(ask.max_inline_bytes);
        let mut timing = Timing {
            queued_ms: cx.queued_ms,
            ..Timing::default()
        };
        let cli = |out: &JobOutput, revision, timing: Timing| {
            let outcome = match cli_outcome(out, inline, cx.spill) {
                Ok(o) => o,
                Err(WireError::FileWrite(p)) => Outcome::failed(
                    FailedOutcome::RefusedPath,
                    format!("the engine writes no file a command names (--out {p})"),
                ),
                Err(e) => Outcome::failed(FailedOutcome::Protocol, e.to_string()),
            };
            let mut a = Answer::new(id.clone(), outcome, revision);
            a.meta.timing = Some(timing);
            a
        };
        let failed = |outcome, message: &str| {
            Answer::new(id.clone(), Outcome::failed(outcome, message), None)
        };
        let stopped = |stop: Stop, done: &[&str]| {
            let all = ["pin", "prepare", "compute"];
            let (outcome, why) = match stop {
                Stop::Cancelled => (FailedOutcome::Cancelled, "cancelled"),
                Stop::Deadline => (FailedOutcome::Deadline, "the deadline passed"),
            };
            let mut a = Answer::new(id.clone(), Outcome::failed(outcome, why), None);
            a.meta.work = Some(WorkDone {
                work_done_ms: start.elapsed().as_millis() as u64,
                skipped_phases: all
                    .iter()
                    .filter(|p| !done.contains(p))
                    .map(|p| (*p).to_string())
                    .collect(),
            });
            a
        };
        // Decode and validate: planning reads only the request's shipped
        // inputs (its diff text, its request files), no workspace.
        let command = match decode(&ask.argv) {
            Ok(c) => c,
            Err(out) => return cli(&out, None, timing),
        };
        let reads = PlanReads::shipped(
            ask.diff_text.clone(),
            ask.request_files.clone().unwrap_or_default(),
        );
        let (command, plan_cx) = match decided(command, &ask, &reads) {
            Ok(d) => d,
            Err(why) => return failed(FailedOutcome::Protocol, &why),
        };
        let universe = job_kind(&command).map(|(_, u)| u);
        let wants_sited = reads_sited(&command);
        let planned = plan(command, true, &plan_cx);
        let wanted = match &planned {
            Planned::Failed(f) => return cli(&f.output, None, timing),
            Planned::Ready { reads, .. } => reads.clone(),
        };
        drop(planned);
        // The session's workspace and universe.
        if let Some((other, _)) = wanted
            .iter()
            .find(|(p, _)| std::path::absolute(p).unwrap_or_else(|_| p.clone()) != open.absolute)
        {
            return failed(
                FailedOutcome::NotThisWorkspace,
                &format!(
                    "workspace '{}' is not this session's ('{}')",
                    other.display(),
                    open.workspace.display()
                ),
            );
        }
        let single = open.universe == Universe::SingleApp;
        if universe.is_some_and(|u| (u == ViewUniverse::SingleApp) != single) {
            return failed(
                FailedOutcome::NotThisWorkspace,
                &format!(
                    "this session serves the {} universe; ask a session of the other",
                    open.universe.as_str()
                ),
            );
        }
        // Admission (§4.5): this request holds memory from here on; a
        // reclaim in progress holds it at the gate (bounded: the reclaim
        // makes one attempt and reopens).
        let is_stopped = || (cx.stop)().is_some();
        let Some(_admitted) = open.budget.admit(&is_stopped) else {
            return stopped((cx.stop)().unwrap_or(Stop::Cancelled), &[]);
        };
        let over_budget = |r: &al_sem::engine::resident::budget::Refusal| {
            let mut a = failed(FailedOutcome::Budget, &r.message());
            a.meta.budget = Some(r.figures());
            a
        };
        // Freshness and pin: one state for the whole ask.
        (cx.progress)("pin");
        // A tests select part on a model engine (the workspace's own tests)
        // reads the sited graph: the revision must have it (M0's pin_sited,
        // which turns the graph on once). So does an impact up part
        // (agent-tasks B1), and every command that walks the sited graph
        // beside the model (`reads_sited`: the callers' context questions,
        // explain --callers-context, query touches --field --from).
        let part_is = |p: &str| {
            ask.argv.iter().any(|a| *a == format!("--part={p}"))
                || ask.argv.windows(2).any(|w| w[0] == "--part" && w[1] == p)
        };
        let reads_sited = ((ask.argv.first().is_some_and(|c| c == "tests")
            && (part_is("select") || part_is("event-select")))
            || (ask.argv.first().is_some_and(|c| c == "impact") && part_is("up"))
            || wants_sited)
            && !open.session.is_graph_only();
        // The model rows the job's demand reads beyond the revision's
        // (engine limits B1): `None` on the first pass; the job's own
        // assembly needs once the pinned revision refused it for them
        // (`PrepareError::Needs`). The second pass pins with `pin_needs`
        // (the session's needs widen and the model is rebuilt once; every
        // later build keeps them) and asks again. Every job kind is covered:
        // the job's demand is the one statement of what it reads.
        let mut needs_more: Option<al_sem::program::model::workspace::AssemblyNeeds> = None;
        let (pinned, out, revision, compute) = loop {
            let pin = match needs_more {
                Some(n) => open
                    .session
                    .pin_needs(ask.freshness, n, cx.stop)
                    .and_then(|p| {
                        if reads_sited {
                            // The widened revision with its sited graph (a
                            // build of the widened model, never a narrower one:
                            // the session's needs stay widened).
                            open.session
                                .pin_sited(ask.freshness, cx.stop)
                                .map(|s| Pinned {
                                    waited_for_build_ms: p.waited_for_build_ms
                                        + s.waited_for_build_ms,
                                    ..s
                                })
                        } else {
                            Ok(p)
                        }
                    }),
                None if reads_sited => open.session.pin_sited(ask.freshness, cx.stop),
                None => open.session.pin(ask.freshness, cx.stop),
            };
            let pinned = match pin {
                Ok(p) => p,
                Err(PinError::Stopped(s)) => return stopped(s, &[]),
                Err(PinError::Unstable(m)) => return failed(FailedOutcome::InputsUnstable, &m),
                Err(PinError::Budget(r)) => return over_budget(&r),
            };
            timing.waited_for_build_ms += pinned.waited_for_build_ms;
            if let Some(s) = (cx.stop)() {
                return stopped(s, &["pin"]);
            }
            // Bind: plan again over the pinned read (it may read nothing else).
            let command = match decode(&ask.argv) {
                Ok(c) => c,
                Err(out) => return cli(&out, None, timing),
            };
            let (command, mut bound) = match decided(command, &ask, &reads) {
                Ok(d) => d,
                Err(why) => return failed(FailedOutcome::Protocol, &why),
            };
            bound.inputs = Some(Arc::clone(pinned.built.inputs()));
            let planned = plan(command, true, &bound);
            let reader = reader_for(planned.reads(), &bound);
            let slots = [Slot::new()];
            let jobs = make_jobs(vec![planned], &reader, &slots);
            let job = &*jobs[0];
            (cx.progress)("prepare");
            let served = SERVED_COMMANDS.contains(&job.name());
            let compute = Instant::now();
            let (out, revision) = match &pinned.built {
                Built::Revision(rev) if served => {
                    // Every fill and the trees reserve first (fill workers are
                    // counted while they hold theirs).
                    let refused = std::sync::Mutex::new(None);
                    // Each estimate is read, and each peak observed, in the
                    // work's size class (its roots): a large request's peak never
                    // becomes a small one's estimate.
                    let reserve = |kind: &'static str,
                                   units: usize|
                     -> Result<
                        al_sem::engine::resident::store::Guard<'_>,
                        String,
                    > {
                        let case = if kind == "trees" {
                            Case::Trees
                        } else {
                            Case::Fill(kind)
                        };
                        let units = units as u64;
                        let estimate = open.budget.estimate_sized(case, Default::default(), units);
                        match open.session.reserve_or_reclaim_sized(
                            &open.budget,
                            case,
                            units,
                            estimate,
                            1,
                            &is_stopped,
                        ) {
                            Ok(r) => Ok(Box::new(r)),
                            Err(f) => {
                                let m = f.message();
                                *refused.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
                                Err(m)
                            }
                        }
                    };
                    let ctl = Control {
                        stop: cx.stop,
                        reserve: &reserve,
                    };
                    let answered = rev.answer_timed(job, &ctl);
                    open.session.update_floor();
                    match answered {
                        Ok((out, (fill_ms, compute_ms))) => {
                            timing.shared_fill_ms = fill_ms;
                            timing.compute_ms = compute_ms;
                            (out, Some(rev.id.clone()))
                        }
                        Err(PrepareError::Cancelled) => {
                            return stopped(Stop::Cancelled, &["pin"]);
                        }
                        Err(PrepareError::Deadline) => return stopped(Stop::Deadline, &["pin"]),
                        Err(PrepareError::Budget(m)) => {
                            return match refused.lock().unwrap_or_else(|p| p.into_inner()).take() {
                                Some(r) => over_budget(&r),
                                None => failed(FailedOutcome::Budget, &m),
                            };
                        }
                        Err(PrepareError::Engine(m)) => {
                            return failed(FailedOutcome::EngineError, &m);
                        }
                        // The revision lacks the rows the job reads: widen and
                        // ask again, once. A widened revision that still lacks
                        // them is an engine error, never a loop.
                        Err(PrepareError::Needs(n)) if needs_more.is_none() => {
                            needs_more = Some(n);
                            continue;
                        }
                        Err(PrepareError::Needs(n)) => {
                            return failed(
                                FailedOutcome::EngineError,
                                &format!(
                                    "'{}' needs model rows ({n:?}) the widened revision \
                                 did not build",
                                    job.name()
                                ),
                            );
                        }
                    }
                }
                // A graph-only engine (agent-tasks M0-2) answers a sited-graph
                // job off its graph and refuses every other with the reason.
                Built::Graph(g) => match g.answer(job) {
                    Ok(out) => (out, Some(g.id.clone())),
                    Err(PrepareError::Engine(m)) => return failed(FailedOutcome::EngineError, &m),
                    Err(PrepareError::Cancelled) => return stopped(Stop::Cancelled, &["pin"]),
                    Err(PrepareError::Deadline) => return stopped(Stop::Deadline, &["pin"]),
                    Err(PrepareError::Budget(m)) => return failed(FailedOutcome::Budget, &m),
                    Err(PrepareError::Needs(n)) => {
                        return failed(
                            FailedOutcome::EngineError,
                            &format!(
                                "'{}' needs model rows ({n:?}); a graph-only engine builds no model",
                                job.name()
                            ),
                        );
                    }
                },
                Built::Failed(f) if served => (answer_failed_build(job, &f.failure), None),
                // The one-shot job path over the pinned read: the same inputs,
                // its own model (equal to the revision's by the stage-4 contract).
                Built::Revision(rev) => {
                    ONE_SHOT_ANSWERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (
                        al_sem::engine::batch::standalone_output(job),
                        Some(rev.id.clone()),
                    )
                }
                Built::Failed(_) => {
                    ONE_SHOT_ANSWERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (al_sem::engine::batch::standalone_output(job), None)
                }
            };
            break (pinned, out, revision, compute);
        };
        if timing.compute_ms == 0 {
            timing.compute_ms = compute.elapsed().as_millis() as u64;
        }
        (cx.progress)("compute");
        let mut a = cli(&out, revision, timing);
        a.meta.stale = pinned.stale;
        if let Outcome::Cli { changed_paths, .. } = &mut a.outcome {
            *changed_paths = pinned.changed_paths;
        }
        a
    }

    /// Whether the command reads its diff from stdin (`--diff -`).
    fn reads_stdin(command: &Commands) -> bool {
        match command {
            Commands::Digest(d) => d.diff.as_deref() == Some("-"),
            Commands::Explain(e) => e.diff.as_deref() == Some("-"),
            Commands::Tests(t) => t.diff.as_deref() == Some("-"),
            Commands::Impact(t) => t.diff.as_deref() == Some("-"),
            _ => false,
        }
    }

    /// `alsem engine-ask -- <command line>`: decode the command line, decide
    /// its file-system questions here (the front end's job, r3 §4.3), read
    /// its stdin if it asks for it, ask an engine child, and deliver the
    /// answer: its exact stdout and stderr and its exit code. A `kind:
    /// "failed"` answer prints its outcome and message, exit 1.
    pub(super) fn run_engine_ask(a: EngineAskCli) -> ExitCode {
        let parsed =
            Cli::try_parse_from(std::iter::once("alsem").chain(a.argv.iter().map(String::as_str)));
        let command = match parsed {
            Ok(cli) => cli.command,
            Err(e) => e.exit(),
        };
        let streams = JobStreams {
            stdout: PathBuf::new(),
            stderr: PathBuf::new(),
        };
        let Some(workspace) = job_paths(&command, &streams).workspaces.into_iter().next() else {
            return usage("al-sem: engine-ask: the command names no workspace".into());
        };
        let single_app = job_kind(&command).is_some_and(|(_, u)| u == ViewUniverse::SingleApp);
        let Ok(freshness) = serde_json::from_value(serde_json::json!(a.freshness)) else {
            return usage(format!(
                "al-sem: engine-ask: --freshness must be fresh, latest-built or verify, not '{}'",
                a.freshness
            ));
        };
        let mut params = ask_params(command, a.argv, a.max_inline);
        params.freshness = freshness;
        if a.params {
            let _ = writeln!(
                std::io::stdout(),
                "{}",
                serde_json::to_string(&params).unwrap_or_default()
            );
            return ExitCode::SUCCESS;
        }
        let program = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => return usage(format!("al-sem: engine-ask: {e}")),
        };
        let mut cfg = FrontConfig::new(program, workspace);
        if single_app {
            cfg.universe = Universe::SingleApp;
        }
        let mut front = match EngineFront::new(cfg) {
            Ok(f) => f,
            Err(e) => return usage(format!("al-sem: engine-ask: {e}")),
        };
        let answer = front.ask(params);
        let code = deliver(answer.outcome);
        front.shutdown();
        code
    }

    /// The `session/ask` params a front end sends for a decoded command
    /// (design §3, §4.3): its file-system questions decided here, through
    /// this process's file system (the diff root, `--changed`'s
    /// file-or-list); its stdin read if it reads `--diff -`; and the bytes of
    /// every file its planning reads (`requestFiles`), read here by planning
    /// it once with no workspace bound. The child then probes and reads
    /// nothing for the request.
    pub(super) fn ask_params(
        command: Commands,
        argv: Vec<String>,
        max_inline: Option<u64>,
    ) -> AskParams {
        let plan_reads = PlanReads::process();
        let (command, cx) = decide(command, PlanCx::new(&plan_reads), None);
        let (diff_root, path_anchors) = decision_to_wire(&cx.diff_root_decided);
        let decisions = Decisions {
            changed_is_file: changed_is_file(&command),
            diff_root,
            path_anchors,
        };
        let diff_text = reads_stdin(&command)
            .then(|| cx.stdin_text().map(str::to_string))
            .flatten();
        // Planning reads the request's files through `cx` (recorded once).
        drop(plan(command, true, &cx));
        let files = plan_reads.files();
        let request_files = (!files.reads.is_empty() || !files.exists.is_empty()).then_some(files);
        AskParams {
            argv,
            diff_text,
            request_files,
            decisions: Some(decisions),
            max_inline_bytes: max_inline,
            ..AskParams::default()
        }
    }

    /// The MCP front end's decisions (context-server design r3 §4.3): the
    /// argv decoded with this binary's clap and decided by the CLI's own
    /// [`decide`], through the file system now and the call's diff text, as
    /// `engine-ask` decides. A command line that does not decode has none
    /// (the child answers clap's error).
    struct CliDecide;

    impl al_sem::mcp::Decide for CliDecide {
        fn decide(&self, argv: &[String], diff_text: Option<&str>) -> Option<Decisions> {
            let cli = Cli::try_parse_from(
                std::iter::once("alsem").chain(argv.iter().map(String::as_str)),
            )
            .ok()?;
            let reads = PlanReads::request(diff_text.map(str::to_string), Box::new(ProcessFs));
            let (command, cx) = decide(cli.command, PlanCx::new(&reads), None);
            let (diff_root, path_anchors) = decision_to_wire(&cx.diff_root_decided);
            Some(Decisions {
                changed_is_file: changed_is_file(&command),
                diff_root,
                path_anchors,
            })
        }
    }

    /// `alsem mcp`: serve MCP on stdin/stdout (`al_sem::mcp`). stdout
    /// carries only protocol: fd 1 is moved to the protocol stream and
    /// pointed at stderr, as the engine child does.
    pub(super) fn run_mcp(m: McpCli) -> ExitCode {
        let Some(freshness) = al_sem::mcp::tools::Freshness::parse(&m.freshness) else {
            return usage(format!(
                "al-sem: mcp: --freshness must be fresh, latest-built or verify, not '{}'",
                m.freshness
            ));
        };
        let program = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => return usage(format!("al-sem: mcp: {e}")),
        };
        let out = match protocol_stdout() {
            Ok(out) => out,
            Err(e) => return usage(format!("al-sem: mcp: {e}")),
        };
        let size = |flag: &str, v: Option<&str>| {
            v.map(al_sem::engine::resident::budget::parse_bytes)
                .transpose()
                .map_err(|e| format!("al-sem: mcp: {flag}: {e}"))
        };
        let memory_budget = match size("--memory-budget", m.memory_budget.as_deref()) {
            Ok(b) => b,
            Err(e) => return usage(e),
        };
        let total_budget = match size("--total-budget", m.total_budget.as_deref()) {
            Ok(b) => b,
            Err(e) => return usage(e),
        };
        if m.max_children == 0 {
            return usage("al-sem: mcp: --max-children must be at least 1".into());
        }
        let mut cfg = al_sem::mcp::McpConfig::new(
            program,
            al_sem::mcp::tools::Defaults {
                workspace: m.workspace,
                universe: if m.single_app {
                    al_sem::mcp::tools::Universe::SingleApp
                } else {
                    al_sem::mcp::tools::Universe::CrossApp
                },
                freshness,
            },
            m.output_root
                .map_or_else(al_sem::mcp::default_output_root, PathBuf::from),
        );
        cfg.memory_budget = memory_budget;
        cfg.low_mem = m.low_mem;
        cfg.total_budget = total_budget;
        cfg.idle_timeout_secs = m.idle_timeout;
        cfg.max_children = m.max_children;
        let stdin = std::io::BufReader::new(std::io::stdin().lock());
        match al_sem::mcp::serve(cfg, Arc::new(CliDecide), stdin, Box::new(out)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "al-sem: mcp: {e}");
                ExitCode::from(1)
            }
        }
    }

    /// Bytes a spill file holds, checked against its length and hash.
    fn spilled(f: &al_sem::wire::SpillFile) -> Result<Vec<u8>, String> {
        let bytes = std::fs::read(&f.path).map_err(|e| format!("{}: {e}", f.path))?;
        if bytes.len() as u64 != f.bytes
            || al_sem::engine::ids::sha256_bytes_hex(&bytes) != f.sha256
        {
            return Err(format!(
                "{}: length or hash differs from the answer",
                f.path
            ));
        }
        let _ = std::fs::remove_file(&f.path);
        Ok(bytes)
    }

    /// Write an answer's streams and return its exit.
    fn deliver(outcome: Outcome) -> ExitCode {
        let failed = |line: String| ExitCode::from(replay(&JobOutput::lines(&[line], 1), 1));
        match outcome {
            Outcome::Cli {
                exit_code,
                stdout,
                stderr,
                ..
            } => {
                let stdout = match stdout {
                    Stdout::Text(t) => t.into_bytes(),
                    Stdout::File(f) => match spilled(&f) {
                        Ok(b) => b,
                        Err(e) => return failed(format!("al-sem: engine-ask: {e}")),
                    },
                };
                let stderr = match stderr {
                    Stderr::Lines(l) => l.bytes().to_vec(),
                    Stderr::File(f) => match spilled(&f) {
                        Ok(b) => b,
                        Err(e) => return failed(format!("al-sem: engine-ask: {e}")),
                    },
                };
                let out = JobOutput {
                    actions: vec![WriteAction::Stderr(stderr), WriteAction::Stdout(stdout)],
                    exit: exit_code,
                };
                ExitCode::from(replay(&out, 1))
            }
            Outcome::Failed {
                outcome,
                message,
                diagnostic_file,
            } => {
                let more = diagnostic_file
                    .map_or_else(String::new, |f| format!(" (full text: {})", f.path));
                failed(format!(
                    "al-sem: engine: {}: {message}{more}",
                    outcome.as_str()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TLS-106: an `analyze --update-baseline` job reads its baseline (it
    /// merges into the old file) and writes it; a plain `--baseline` job only
    /// reads it.
    ///
    /// Mutation (2026-11-20): the `p.reads.push` moved into an `else` of the
    /// `update_baseline` test -> the update job declares no read (red);
    /// restored, green.
    #[test]
    fn analyze_job_declares_its_baseline_read_and_write() {
        use al_sem::engine::batch::manifest::Target;
        let paths = |args: &[&str]| {
            let cli =
                Cli::try_parse_from([&["alsem", "analyze", "ws"][..], args].concat()).unwrap();
            let streams = JobStreams {
                stdout: PathBuf::new(),
                stderr: PathBuf::new(),
            };
            job_paths(&cli.command, &streams)
        };
        let b = PathBuf::from("b.json");
        let update = paths(&["--baseline", "b.json", "--update-baseline"]);
        assert_eq!(update.reads, vec![b.clone()]);
        assert!(update.writes.contains(&Target::File(b.clone())));
        let plain = paths(&["--baseline", "b.json"]);
        assert_eq!(plain.reads, vec![b.clone()]);
        assert!(!plain.writes.contains(&Target::File(b)));
    }

    /// #246 G-2: a digest's admission kind follows `--include-reads`, so only
    /// a flag-on job takes the raised row.
    #[test]
    fn digest_job_kind_follows_include_reads() {
        let kind = |args: &[&str]| {
            let cli = Cli::try_parse_from([&["alsem", "digest", "ws"][..], args].concat()).unwrap();
            job_kind(&cli.command)
        };
        assert_eq!(kind(&[]), Some(("digest", ViewUniverse::CrossApp)));
        assert_eq!(
            kind(&["--include-reads"]),
            Some(("digest reads", ViewUniverse::CrossApp))
        );
        assert_eq!(
            kind(&["--include-reads", "--single-app"]),
            Some(("digest reads", ViewUniverse::SingleApp))
        );
    }

    /// ENG-253: the raise view has its own admission kind (step 0 measured it
    /// above the plain diff's row), cross-app with `--cross-app`; a plain diff
    /// keeps `diff`. Break: return `("diff", ..)` for the view -> this fails.
    #[test]
    fn diff_job_kind_follows_the_raise_view() {
        let kind = |args: &[&str]| {
            let cli =
                Cli::try_parse_from([&["alsem", "diff", "a", "b"][..], args].concat()).unwrap();
            job_kind(&cli.command)
        };
        assert_eq!(kind(&[]), Some(("diff", ViewUniverse::SingleApp)));
        for view in [
            &["--entry", "Send"][..],
            &["--entry-kind", "page-action"],
            &["--raises"],
        ] {
            assert_eq!(kind(view), Some(("diff raises", ViewUniverse::SingleApp)));
        }
        assert_eq!(
            kind(&["--raises", "--cross-app"]),
            Some(("diff raises", ViewUniverse::CrossApp))
        );
    }

    /// Non-TTY stdout (piped) resolves `auto` → `Json`. This is the corpus-differential
    /// contract: differentials always pipe, so they always get JSON under `--format auto`.
    /// The test runner's stdout is non-TTY, so `resolve_auto_format("auto")` exercises the
    /// real `is_terminal() == false` branch here.
    #[test]
    fn auto_format_non_tty_resolves_to_json() {
        // The load-bearing assertion: `auto` under non-TTY stdout (the test harness) → Json.
        assert_eq!(resolve_auto_format("auto", false), OutputFormat::Json);
        // The explicit-string passthroughs.
        assert_eq!(resolve_auto_format("json", false), OutputFormat::Json);
        assert_eq!(
            resolve_auto_format("terminal", false),
            OutputFormat::Terminal
        );
        assert_eq!(resolve_auto_format("sarif", false), OutputFormat::Sarif);
        assert_eq!(
            resolve_auto_format("pr-summary", false),
            OutputFormat::PrSummary
        );
        assert_eq!(resolve_auto_format("html", false), OutputFormat::Html);
    }

    /// All production formats (Terminal/Html) return `Ok` from the pipeline. We drive a
    /// REAL fixture workspace so the primary format-match arm is exercised (NOT the
    /// fail-closed empty_output path).
    /// Json is implemented (Stage A2), Terminal (Stage A3), Html (Stage A4).
    #[test]
    fn stub_formats_return_err() {
        use al_sem::engine::gate::filter::Scope;
        use al_sem::engine::gate::run::{AnalyzeArgs, run_analyze_with_exit};
        use std::path::PathBuf;

        // A real, resolvable workspace fixture (the SARIF/pr-summary differentials use it).
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("r0-corpus")
            .join("ws-d8-commit-in-tx");
        assert!(
            ws.is_dir(),
            "fixture ws-d8-commit-in-tx missing at {} (offline corpus incomplete)",
            ws.display()
        );

        // Terminal is implemented (Stage A3) — must succeed.
        {
            let args = AnalyzeArgs {
                workspace: ws.to_string_lossy().to_string(),
                min_severity: None,
                detector: None,
                preset: Some("transaction-integrity".to_string()),
                scope: Scope::Primary,
                limit: None,
                format: OutputFormat::Terminal,
                sarif_version_override: None,
                fail_on: None,
                require_dependencies: false,
                baseline: None,
                update_baseline: false,
                disable_inline_suppression: false,
                group_by: None,
                deterministic: false,
                with_evidence: false,
                single_app: false,
                focus: None,
            };
            let inputs = args.read_inputs();
            let result = run_analyze_with_exit(&inputs, &args.read_request(), &args, "test");
            assert!(
                result.is_ok(),
                "Terminal format must succeed (Stage A3 implemented); got: {result:?}"
            );
        }
        // Html is implemented (Stage A4) — must succeed.
        {
            let args = AnalyzeArgs {
                workspace: ws.to_string_lossy().to_string(),
                min_severity: None,
                detector: None,
                preset: Some("transaction-integrity".to_string()),
                scope: Scope::Primary,
                limit: None,
                format: OutputFormat::Html,
                sarif_version_override: None,
                fail_on: None,
                require_dependencies: false,
                baseline: None,
                update_baseline: false,
                disable_inline_suppression: false,
                group_by: None,
                deterministic: false,
                with_evidence: false,
                single_app: false,
                focus: None,
            };
            let inputs = args.read_inputs();
            let result = run_analyze_with_exit(&inputs, &args.read_request(), &args, "test");
            assert!(
                result.is_ok(),
                "Html format must succeed (Stage A4 implemented); got: {result:?}"
            );
        }
    }

    /// #277 final r2 R2-3 (FR-12): the jobs are made in a loop. 100 000 jobs
    /// on a 256 KiB stack: one frame per job would overflow it.
    #[test]
    fn make_jobs_runs_in_constant_stack() {
        const JOBS: usize = 100_000;
        let made = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let planned: Vec<Planned> = (0..JOBS).map(|_| failed("x", 1, 1)).collect();
                let reader = WorkspaceReader::new(vec![]);
                let slots: Vec<Slot> = (0..JOBS).map(|_| Slot::new()).collect();
                make_jobs(planned, &reader, &slots).len()
            })
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(made, JOBS);
    }

    /// #277 final r2 R2-5 (D3): while a batch's jobs are made, a job that gives
    /// its read up early does not make the next job on that workspace read it
    /// again; once every job is made, the reader holds no read.
    #[test]
    fn make_jobs_reads_a_workspace_once() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::sync::{Arc, Weak};
        let ws =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus/ws-d1-multi-caller");
        let needs = WorkspaceNeeds::default();
        let first: Rc<RefCell<Weak<_>>> = Rc::default();
        let failed_job = || -> Box<dyn Job> {
            Box::new(Failed {
                output: JobOutput::lines(&["x".to_string()], 1),
                write_failure_exit: 1,
            })
        };
        let plan = |make: Box<MakeJob>| Planned::Ready {
            reads: vec![(ws.clone(), needs)],
            make,
        };
        let (path, seen) = (ws.clone(), Rc::clone(&first));
        let early = plan(Box::new(move |reader, _| {
            // Read, then give it up at once, as a job failing before its view.
            *seen.borrow_mut() = Arc::downgrade(&reader.read(&path, needs));
            failed_job()
        }));
        let (path, seen) = (ws.clone(), Rc::clone(&first));
        let next = plan(Box::new(move |reader, _| {
            let read = reader.read(&path, needs);
            let shared = seen.borrow().upgrade();
            assert!(
                shared.is_some_and(|s| Arc::ptr_eq(&s, &read)),
                "the workspace was read twice"
            );
            failed_job()
        }));
        let planned = vec![early, next];
        let reader =
            WorkspaceReader::new(planned.iter().flat_map(Planned::reads).collect::<Vec<_>>());
        let slots = [Slot::new(), Slot::new()];
        let jobs = make_jobs(planned, &reader, &slots);
        assert_eq!(jobs.len(), 2);
        assert!(
            first.borrow().upgrade().is_none(),
            "the reader kept the read past the jobs' making"
        );
    }

    // ── request-scoped planning (context-server design r3 §4.3, T-plan) ──

    use al_sem::engine::batch::plan_cx::{PROCESS_STDIN_READS, PlanFs, ProcessFs};
    use al_sem::program::inputs::WorkspaceInputs;
    use std::sync::atomic::Ordering;

    /// A request over the process's file system whose stdin is `stdin`.
    fn request(stdin: Option<&str>) -> PlanCx {
        PlanCx::new(&PlanReads::request(
            stdin.map(str::to_string),
            Box::new(ProcessFs),
        ))
    }

    /// The CLI's request: real stdin, the file system now.
    fn cli_request() -> PlanCx {
        PlanCx::new(&PlanReads::process())
    }

    /// `ws-explain`, absolute.
    fn explain_ws() -> String {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-explain")
            .to_string_lossy()
            .into_owned()
    }

    /// A diff of `ws-explain` changing `PostOrder` only.
    const DIFF_POST: &str = "--- a/src/post.al\n+++ b/src/post.al\n@@ -14,5 +14,5 @@\n         if IsHandled then\n             exit;\n-        Order.Posted := false;\n+        Order.Posted := true;\n         Order.Validate(Status, Order.Status::Posted);\n         Order.Modify(true);\n";

    /// A diff of `ws-explain` changing `Archive` only.
    const DIFF_ARCHIVE: &str = "--- a/src/post.al\n+++ b/src/post.al\n@@ -24,5 +24,5 @@\n     begin\n         Order.Status := Order.Status::Archived;\n-        Order.Modify(true);\n+        Order.Modify();\n         Commit();\n     end;\n";

    /// `alsem <args>` decided and planned through `cx` and run through the
    /// driver as a standalone run does, its writes held: (stdout bytes,
    /// stderr bytes, exit).
    fn run_through(args: &[&str], cx: PlanCx) -> (Vec<u8>, Vec<u8>, u8) {
        let cli = Cli::try_parse_from(std::iter::once("alsem").chain(args.iter().copied()))
            .expect("the argv parses");
        let (command, cx) = decide(cli.command, cx, None);
        let planned = plan(command, false, &cx);
        let reader = reader_for(planned.reads(), &cx);
        let slots = [Slot::new()];
        let jobs = make_jobs(vec![planned], &reader, &slots);
        let out = al_sem::engine::batch::standalone_output(&*jobs[0]);
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        for a in out.actions {
            match a {
                WriteAction::Stdout(b) => stdout.extend(b),
                WriteAction::Stderr(b) => stderr.extend(b),
                // A front end's summary (MCP output plan 1b/1e): no stream.
                WriteAction::Summary(_) => {}
                other => panic!("no file write expected: {other:?}"),
            }
        }
        (stdout, stderr, out.exit)
    }

    /// T-plan: two `--diff -` requests made one after the other in ONE
    /// process, each with its own diff text, answer their own bytes, and each
    /// equals the same diff read from a file (the CLI's route). The process's
    /// stdin is never read. Before, `--diff -` read a process `OnceLock`, so
    /// the second request answered the first diff's cards.
    #[test]
    fn sequential_diff_requests_get_their_own_bytes() {
        let ws = explain_ws();
        let stdin_reads = PROCESS_STDIN_READS.load(Ordering::SeqCst);
        let ask = |text: &str| {
            run_through(
                &["explain", &ws, "--diff", "-", "--format", "json"],
                request(Some(text)),
            )
        };
        let post = ask(DIFF_POST);
        let archive = ask(DIFF_ARCHIVE);
        assert_eq!((post.2, archive.2), (0, 0), "both resolve a routine");
        assert_ne!(post.0, archive.0, "two diffs, two answers");
        let names = |out: &[u8]| {
            let doc: serde_json::Value = serde_json::from_slice(out).expect("JSON");
            doc["cards"]
                .as_array()
                .expect("cards")
                .iter()
                .map(|c| c["routine"]["name"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&post.0), ["PostOrder"]);
        assert_eq!(names(&archive.0), ["Archive"]);
        // The oracle: the same diffs as files, through the CLI's context.
        let dir = tempfile::tempdir().unwrap();
        for (text, got) in [(DIFF_POST, &post), (DIFF_ARCHIVE, &archive)] {
            let file = dir.path().join("d.diff");
            std::fs::write(&file, text).unwrap();
            let file = file.to_string_lossy().into_owned();
            let cli = run_through(
                &["explain", &ws, "--diff", &file, "--format", "json"],
                cli_request(),
            );
            assert_eq!(&cli, got, "a request's bytes equal the CLI's");
        }
        assert_eq!(
            PROCESS_STDIN_READS.load(Ordering::SeqCst),
            stdin_reads,
            "a request context never reads the process's stdin"
        );
    }

    /// T-plan: a request that carries no diff text fails its `--diff -` as an
    /// unreadable stdin does (exit 3), and never reads the process's stdin
    /// (in a resident server that stream is the protocol).
    #[test]
    fn diff_stdin_without_text_never_reads_process_stdin() {
        let ws = explain_ws();
        let stdin_reads = PROCESS_STDIN_READS.load(Ordering::SeqCst);
        let (stdout, stderr, exit) = run_through(&["explain", &ws, "--diff", "-"], request(None));
        assert_eq!(exit, 3);
        assert!(stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&stderr),
            "al-sem: explain: failed to read diff from stdin\n"
        );
        assert_eq!(PROCESS_STDIN_READS.load(Ordering::SeqCst), stdin_reads);
    }

    /// T-plan: requests of ONE run planned at once on two threads, each
    /// through its own context over the run's shared reads, record only their
    /// own touched paths (a batch job's reads, D2.4). Before, one process list
    /// took both plans' paths.
    #[test]
    fn concurrent_plans_keep_their_touched_paths() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let dir = tempfile::tempdir().unwrap();
        let side = |name: &str, ws: &str, text: &str| {
            let diff = dir.path().join(format!("{name}.diff"));
            std::fs::write(&diff, text).unwrap();
            (root.join(ws), diff)
        };
        let a = side("a", "ws-explain", DIFF_POST);
        let b = side("b", "ws-rules", DIFF_ARCHIVE);
        let barrier = std::sync::Barrier::new(2);
        let reads = PlanReads::process();
        let plan_many = |(ws, diff): &(PathBuf, PathBuf)| {
            barrier.wait();
            let mut touched = Vec::new();
            for _ in 0..100 {
                let cli = Cli::try_parse_from([
                    "alsem",
                    "digest",
                    &ws.to_string_lossy(),
                    "--diff",
                    &diff.to_string_lossy(),
                ])
                .unwrap();
                let (command, cx) = decide(cli.command, PlanCx::new(&reads), None);
                drop(plan(command, true, &cx));
                touched.push(cx.take_touched());
            }
            touched
        };
        let (ta, tb) = std::thread::scope(|s| {
            let ta = s.spawn(|| plan_many(&a));
            let tb = s.spawn(|| plan_many(&b));
            (ta.join().unwrap(), tb.join().unwrap())
        });
        for ((ws, diff), other, runs) in [(&a, &b, &ta), (&b, &a, &tb)] {
            for touched in runs {
                assert!(touched.contains(diff), "its diff: {touched:?}");
                assert!(touched.contains(ws), "its workspace: {touched:?}");
                assert!(
                    !touched.contains(&other.1) && !touched.contains(&other.0),
                    "another plan's path: {touched:?}"
                );
            }
        }
    }

    /// Review r2 #16: the diff root's probes (`canonicalize`, the `.git`
    /// checks, `metadata`, the current directory) are asked of the request's
    /// context, never the process. A file system that exists only in the
    /// context decides the root.
    #[test]
    fn diff_root_probes_are_the_requests_inputs() {
        struct Virtual;
        impl PlanFs for Virtual {
            fn read(&self, _: &Path) -> std::io::Result<Vec<u8>> {
                Err(std::io::Error::other("no file"))
            }
            fn exists(&self, path: &Path) -> bool {
                path == Path::new("/virtual/repo/.git")
            }
            fn canonicalize(&self, path: &Path) -> std::io::Result<PathBuf> {
                Ok(Path::new("/virtual/repo/apps").join(path))
            }
            fn is_dir(&self, path: &Path) -> std::io::Result<bool> {
                Ok(path == Path::new("vroot"))
            }
            fn absolute(&self, path: &Path) -> std::io::Result<PathBuf> {
                Ok(Path::new("/virtual/repo").join(path))
            }
            fn read_stdin(&self) -> Option<String> {
                None
            }
        }
        let cx = PlanCx::new(&PlanReads::request(None, Box::new(Virtual)));
        // The decided root and its anchors' spellings.
        let decided = |ws: &str, root: Option<&str>| {
            decide_diff_root("digest", ws, root, true, &cx, None)
                .map(|p| (p.root.clone(), p.anchor_spellings()))
        };
        // Auto mode: the nearest `.git` above the canonical workspace; the
        // anchors (#363) are the context's lexical then canonical workspace.
        assert_eq!(
            decided("ws", None),
            Ok((
                DiffRoot::GitTop("apps/ws".into()),
                vec!["/virtual/repo/ws".into(), "/virtual/repo/apps/ws".into()]
            ))
        );
        // `--diff-root`: a folder only the context has, then a lexical
        // containment through the context's current directory.
        assert_eq!(
            decided("vroot/ws", Some("vroot")),
            Ok((
                DiffRoot::Explicit("ws".into()),
                vec![
                    "/virtual/repo/vroot/ws".into(),
                    "/virtual/repo/apps/vroot/ws".into()
                ]
            ))
        );
        assert_eq!(
            cx.take_touched(),
            [
                PathBuf::from("ws"),
                PathBuf::from("/virtual/repo/apps/ws/.git"),
                PathBuf::from("/virtual/repo/apps/.git"),
                PathBuf::from("/virtual/repo/.git"),
                PathBuf::from("vroot/ws"),
                PathBuf::from("vroot"),
            ]
        );

        // #363 spec §5: `impact --path-anchor` replaces the anchors, exactly its
        // values in order (`..` dropped; all dropped is none, never the probed
        // ones), and only the base part (`--part main --diff`) takes it.
        let impact = |extra: &[&str]| {
            let argv = ["alsem", "impact", "ws", "--diff", "-"].iter().chain(extra);
            let command = Cli::try_parse_from(argv).unwrap().command;
            diff_root_of(&command, &cx).map(|d| d.map(|p| p.anchor_spellings()))
        };
        let main = ["--part", "main"];
        assert_eq!(
            impact(&[&main[..], &["--path-anchor=/b/ws", "--path-anchor=/a/ws"]].concat()),
            Some(Ok(vec!["/b/ws".to_string(), "/a/ws".to_string()]))
        );
        assert_eq!(
            impact(&[&main[..], &["--path-anchor=/t/../ws"]].concat()),
            Some(Ok(vec![]))
        );
        assert_eq!(
            impact(&["--path-anchor=/b/ws"]),
            Some(Err(PATH_ANCHOR_SCOPE.to_string()))
        );
        assert_eq!(
            impact(&["--part", "up", "--path-anchor=/b/ws"]),
            Some(Err(PATH_ANCHOR_SCOPE.to_string()))
        );
        // Without it, the main part's anchors are the probed ones.
        assert_eq!(
            impact(&main),
            Some(Ok(vec![
                "/virtual/repo/ws".into(),
                "/virtual/repo/apps/ws".into()
            ]))
        );
        cx.take_touched();
    }

    /// r3 §4.3: `make_job` (planning) probes no file system. A request whose
    /// caller decided the diff root and `--changed` plans `digest --diff -`
    /// and `explain --diff -` over a file system that panics on every
    /// question.
    #[test]
    fn planning_probes_no_file_system() {
        struct Refuses;
        impl PlanFs for Refuses {
            fn read(&self, p: &Path) -> std::io::Result<Vec<u8>> {
                panic!("planning read {}", p.display())
            }
            fn exists(&self, p: &Path) -> bool {
                panic!("planning probed {}", p.display())
            }
            fn canonicalize(&self, p: &Path) -> std::io::Result<PathBuf> {
                panic!("planning canonicalized {}", p.display())
            }
            fn is_dir(&self, p: &Path) -> std::io::Result<bool> {
                panic!("planning asked metadata of {}", p.display())
            }
            fn absolute(&self, p: &Path) -> std::io::Result<PathBuf> {
                panic!("planning made {} absolute", p.display())
            }
            fn read_stdin(&self) -> Option<String> {
                panic!("planning read stdin")
            }
        }
        for argv in [
            ["alsem", "digest", "ws", "--diff", "-"],
            ["alsem", "explain", "ws", "--diff", "-"],
        ] {
            let decoded = Cli::try_parse_from(argv).unwrap().command;
            let reads = PlanReads::request(Some(DIFF_POST.into()), Box::new(Refuses));
            let shipped = Some((None, Some(Ok(DiffRoot::GitTop("apps/ws".into()).into()))));
            let (decoded, cx) = decide(decoded, PlanCx::new(&reads), shipped);
            let planned = plan(decoded, false, &cx);
            assert!(matches!(planned, Planned::Ready { .. }), "{argv:?}");
            assert!(cx.take_touched().is_empty(), "{argv:?}: no probe recorded");
        }
    }

    /// r3 §4.3: a request given a workspace read (a resident revision's) makes
    /// its job off that read, never reading the workspace again: the files
    /// are changed on disk after the read and the answer still describes the
    /// read. A request naming another workspace, or needing more than the read
    /// holds, is refused (exit 3) before any job is made.
    #[test]
    fn a_given_workspace_read_answers_and_others_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let src = PathBuf::from(explain_ws());
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::copy(src.join("app.json"), ws.join("app.json")).unwrap();
        for f in ["card.al", "order.al", "post.al", "tests.al"] {
            std::fs::copy(src.join("src").join(f), ws.join("src").join(f)).unwrap();
        }
        let ws_s = ws.to_string_lossy().into_owned();
        let inputs = WorkspaceInputs::read(&ws, &WorkspaceNeeds::default());
        // After the read: `Archive` is renamed on disk.
        let post = ws.join("src/post.al");
        let text = std::fs::read_to_string(&post).unwrap();
        assert_eq!(text.matches("procedure Archive(").count(), 1);
        std::fs::write(
            &post,
            text.replace("procedure Archive(", "procedure Stored("),
        )
        .unwrap();
        let argv = ["explain", &ws_s, "--routine", "Archive", "--format", "json"];
        let given = |inputs: &Arc<WorkspaceInputs>| {
            let mut cx = cli_request();
            cx.inputs = Some(Arc::clone(inputs));
            cx
        };
        let (out, err, exit) = run_through(&argv, given(&inputs));
        assert_eq!(
            exit,
            0,
            "the read still has Archive: {}",
            String::from_utf8_lossy(&err)
        );
        assert!(String::from_utf8_lossy(&out).contains("\"name\": \"Archive\""));
        // The CLI reads the disk now: no such routine.
        assert_eq!(run_through(&argv, cli_request()).2, 2);
        // Another workspace: refused.
        let other = explain_ws();
        let (out, err, exit) =
            run_through(&["explain", &other, "--routine", "Archive"], given(&inputs));
        assert_eq!((exit, out.is_empty()), (3, true));
        assert!(String::from_utf8_lossy(&err).contains("is not the workspace this request reads"));
        // More than the read holds (prove reads the fingerprint rows): refused.
        let (_, _, exit) = run_through(&["prove", &ws_s, "Archive", "may-commit"], given(&inputs));
        assert_eq!(exit, 3);
    }
}
