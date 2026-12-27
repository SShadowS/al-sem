//! `alsem graph` (#63): the program's call graph for diff-scoped test selection.
//!
//! Design and rationale: `docs/superpowers/specs/2026-10-13-callgraph-export-design.md`.
//! This doc is the wire contract (spec §4.2-§4.6 and §5); a consumer may rely on
//! exactly what it states.
//!
//! # Wire format (v1)
//!
//! JSONL, one `{"t": <type>, "v": {...}}` object per line. Line types: `meta`
//! (exactly one, first), then `node` lines sorted by `id`, then `edge` lines
//! sorted by `(caller, callee, kind)`. The output is deterministic for the same
//! input and engine version.
//!
//! `meta.schema` is `"al-sem.callgraph"`, `meta.version` is `1` (a major
//! version). New optional fields and new values of `via`, `conditions`,
//! `hiddenCallers`, `hub`, `assumptions` and node `kind` are additive (an
//! edge's `conditions` gained `onTaskFailure` and `configuredDispatch` that
//! way: a catalogued configured-dispatch arm, labelled, never cut —
//! [`configured_dispatch`]); a consumer must ignore
//! unknown fields and read unknown values fail-safe (an unknown edge `kind` as
//! indirect, an unknown `confidence` as `Open`, an unknown `hiddenCallers` value
//! as hidden callers). A changed meaning or a removed field bumps `version`.
//!
//! # Semantics: may-execute
//!
//! An edge `caller -> callee` means: when `caller` executes, `callee` may
//! execute. Walking edges backwards from a changed routine finds every test that
//! may execute it, with three extra rules for the consumer:
//!
//! - **the universal hub** (`hub: "any"`, `universal: true`, id `h:any`) has no
//!   outgoing edges but stands for "may call anything": treat it as a caller of
//!   every node;
//! - **`hiddenCallers`** on a node: a way it can run that no edge shows. If a
//!   changed routine's reverse cone contains such a node, static reachability is
//!   incomplete for that change;
//! - **`Open` edges** (to and from hubs, and to the one object a call may run,
//!   ENG-1174): the path is a possibility, not a resolved call. A test found
//!   only through `Open` edges is a weaker selection.
//!
//! Nodes (`kind`): `Method` and `Trigger` (routines), `Object` (a runnable object:
//! a run reaches all of its triggers), `ObjectStart` (TLS-52: a start that runs
//! only part of an object, `start` = the folded method, e.g. `runrequestpage`; its
//! lifecycle drops the run's triggers that start does not run), `Hub` (a bounded
//! stand-in for the targets of open call sites: `name` = any procedure with that name and parameter count,
//! `run` = any object of a kind, `record` = any trigger of a record operation,
//! `callbacks` = everything a symbol-only app can call back into, `any`).
//!
//! Edges (`kind`, `via`):
//! - `Direct` `call` — a call; `Interface` `interface` — interface dispatch;
//!   `Event` `eventFlow` — publisher -> subscriber; `Trigger` `implicitTrigger` —
//!   record operation -> table trigger; `Run` `run` — a run of an object, to the
//!   object node, or its start node for a partial start (never straight to a
//!   trigger);
//! - `Trigger` `lifecycle` — object (or start) node -> its triggers, its extensions'
//!   triggers, a page's parts, source-table triggers and platform events, the
//!   objects its actions open, an XmlPort's table triggers;
//! - `Trigger` `clientEvent` — a page's object node -> the event triggers of
//!   its `usercontrol` add-ins (a lifecycle edge only a client's JavaScript
//!   fires: a test walk does not follow it, impact does);
//! - `Run` `declaredRunnable` — a routine declaring a `TestPage`/
//!   `TestRequestPage` variable (or whose object declares one) may run that
//!   object. A plain declaration of a `Page`/`Report`/`XmlPort`/`Query` runs
//!   nothing: a typed `.Run()`/`.RunModal()` and every dispatching builtin on
//!   a typed receiver (`ReportVar.SaveAsPdf()`) is a `run` edge (TLS-51
//!   removed the call-site `declaredRunnable` rule once ENG-19 left it no
//!   source shape);
//! - `Event` `testHandler` — a test -> the handlers it lists; `Run` `testRunner`
//!   — a test -> its codeunit (its `OnRun` runs first);
//! - `Open` edges: `unresolved`, `dynamic`, `dispatchingBuiltin` (into a hub, or
//!   for `unresolved` straight to the one object the call may run: ENG-1174),
//!   `parseRecovered`, `codeLost` (every other routine, when a file lost code:
//!   ENG-593), `coverageMiss` (into `h:any`), `opaqueBody` (code of
//!   an app without source -> its callbacks hub), `hubExpansion` (hub -> what it stands for).
//!
//! `confidence`: `Resolved` (runs whenever the caller runs the site),
//! `OverApprox` (may run: a candidate set, a condition, a rule above), `Open`.
//!
//! Identity: node `id`s are opaque and stable for the same input and engine
//! version (`r:`/`o:`/`s:` + a 96-bit hash, `h:` readable). Join changed code by
//! location: a workspace node's `sourcePath` (relative to its app's source root,
//! `/`-separated) and `line`..`endLine` (1-based; `line` is the `procedure`/
//! `trigger` keyword or access modifier row, attributes excluded).
//!
//! Pruning: the output keeps every workspace routine and every node on a path
//! from a workspace routine to a workspace routine (the universal hub counts as
//! a caller of every node), plus every node with `hiddenCallers` that reaches a
//! workspace routine.

pub mod cone_probe;
pub mod configured_dispatch;
pub mod dep_callers;
pub mod entries;
pub(crate) mod facts;
// `pub(crate)` for the hand-built test world (`project::tests::World`), which
// the resolver's own tests (`resolve::demand`) reuse.
pub mod multi_walk;
pub(crate) mod project;
pub mod reverse;
pub mod sited;
#[cfg(test)]
mod stable_id_tests;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

pub use facts::{ObjectFacts, RoutineFacts, RunTarget, SourceFacts, extract_source_facts};
pub use project::{Cancelled, Inputs, Projection, project, sited_graph};
use project::{Hub, Key};
pub use sited::SitedGraph;

use crate::engine::batch::job::{
    Doc, Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand, ViewFailure,
    ViewNeeds, WorkspaceRead,
};
use crate::engine::batch::output::{JobOutput, WriteAction};
use crate::program::graph::ProgramGraph;
use crate::program::graphify_export::object_kind_str;
use crate::program::node::{AppRef, ObjKey, ObjectNodeId};
use crate::program::resolve::edge::Histogram;
use crate::program::resolved::{ProgramScope, ResolvedProgram};
use crate::snapshot::TrustTier;

/// `meta.schema`.
pub const SCHEMA: &str = "al-sem.callgraph";
/// `meta.version`.
pub const VERSION: u32 = 1;

/// One `node` line.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_type: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// G13: the routine's StableRoutineId, the id `prove`, `digest` and
    /// `fingerprint` use, for a routine with source (a symbol-only routine has
    /// none here). Minted from the same declaration fields the model mints it
    /// from ([`stable_routine_id`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stable_routine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arity: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    /// The other source places of a routine declared more than once (`#if`
    /// arms, or two files, compiled apart): the node's `sourcePath`, `line`
    /// and `endLine` are one of the declarations, and a change at any of these
    /// places is a change of this node. Omitted when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_declarations: Vec<DeclarationPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependency: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol_only: Option<bool>,
    /// `true` on a platform event publisher the engine synthesizes (no
    /// declaration, so no location).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_callers: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub_arg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub universal: Option<bool>,
    /// TLS-52: on an `ObjectStart` node, the start method it stands for
    /// (folded, `runrequestpage`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
}

/// One place a routine is declared at (`Node::other_declarations`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeclarationPlace {
    pub source_path: String,
    pub line: u32,
    pub end_line: u32,
}

/// One `edge` line.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub caller: String,
    pub callee: String,
    pub kind: &'static str,
    pub confidence: &'static str,
    pub via: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<&'static str>,
}

/// The export: `meta`, nodes and edges, ready to write.
pub struct ImpactGraph {
    pub meta: Value,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl ImpactGraph {
    /// The JSONL document (each line ends in `\n`).
    #[must_use]
    pub fn to_jsonl(&self) -> String {
        fn line<T: Serialize>(out: &mut String, t: &str, v: &T) {
            out.push_str("{\"t\":\"");
            out.push_str(t);
            out.push_str("\",\"v\":");
            out.push_str(&serde_json::to_string(v).expect("export rows serialize"));
            out.push_str("}\n");
        }
        let mut out = String::new();
        line(&mut out, "meta", &self.meta);
        for n in &self.nodes {
            line(&mut out, "node", n);
        }
        for e in &self.edges {
            line(&mut out, "edge", e);
        }
        out
    }
}

/// `alsem graph` as a batch job (#277 D9): the export of its workspace's
/// cross-app program, which the view builder lends before any model is built
/// from it ([`export_from_program`]). A view with no other job builds the
/// program alone. Its writes are the JSONL (to `--out` or stdout), or
/// `al-sem graph: <error>` and exit 1.
pub struct GraphJob<'a> {
    pub inputs: &'a dyn WorkspaceRead,
    /// The workspace as this job's command line spells it: the one read of a
    /// path in a batch carries the first job's spelling, and the export's
    /// errors name this one, as standalone does (#277 R7-8).
    pub workspace: &'a Path,
    pub out: Option<&'a str>,
    /// `--keep-local-sources` (agent-tasks design §4.8): keep every routine
    /// of an app loaded from local source (a source-folder dependency, a test
    /// universe's production app) through pruning. `None`: on when such an
    /// app is loaded, so an export with none is the same bytes as before.
    pub keep_local_sources: Option<bool>,
}

impl Job for GraphJob<'_> {
    fn name(&self) -> &'static str {
        "graph"
    }
    fn demands(&self) -> Vec<ViewDemand> {
        ViewDemand::one(self.inputs, false, false, ViewNeeds::GRAPH)
    }

    fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        unreachable!("a graph job reads only the program")
    }

    fn compute(&self, _: SideIx, _: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        unreachable!("a graph job reads only the program")
    }

    /// Only the shared layout refusal (ENG-256), checked before the program
    /// is built; any other outcome comes through `program`.
    fn view_failed(&self, _: SideIx, f: &ViewFailure) -> Result<SideDoc, JobFailure> {
        match &f.target {
            crate::engine::gate::run::TargetFailure::Layout(why) => {
                Ok(SideDoc::new(Err::<ImpactGraph, String>(why.clone())))
            }
            _ => unreachable!("a graph job is done off the program, built or failed"),
        }
    }

    fn program(
        &self,
        _: SideIx,
        program: Result<&ResolvedProgram, &str>,
    ) -> Result<SideDoc, JobFailure> {
        let graph = program
            .map_err(str::to_string)
            .and_then(|p| export_as(p, self.workspace, self.keep_local_sources));
        Ok(SideDoc::new(graph))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        match doc
            .one::<Result<ImpactGraph, String>>()
            .unwrap_or_else(|f| unreachable!("graph fails no side: {f:?}"))
        {
            Err(msg) => JobOutput::lines(&[format!("al-sem graph: {msg}")], 1),
            Ok(graph) => JobOutput {
                actions: vec![WriteAction::out(self.out, graph.to_jsonl())],
                exit: 0,
            },
        }
    }
}

/// The export of a built program: its source facts, the projection and `meta`.
/// The program must be [`ProgramScope::CrossApp`]: a workspace-scoped build has
/// no dependency call-site edges, so its graph would lose them silently.
pub fn export_from_program(program: &ResolvedProgram) -> Result<ImpactGraph, String> {
    export_as(program, &program.meta().inputs.workspace, None)
}

/// The sited graph of a built program (agent-tasks design §1.2 M0-1), of any
/// scope: a workspace-scoped program's graph has no dependency call-site
/// edges, and says so by having none. `cancel` is polled every
/// [`project::CANCEL_EVERY`] sites.
pub fn sited_from_program(
    program: &ResolvedProgram,
    cancel: &dyn Fn() -> bool,
) -> Result<SitedGraph, Cancelled> {
    let _s = crate::engine::perf_trace::span("graph", "graph.sited");
    let pm = program.meta();
    let body = program.body();
    let ctx = &body.ctx;
    let graph = ctx.graph();
    let index = crate::program::resolve::index::ResolveIndex::build(graph);
    // The source facts read every body the program has: under `OnDemand`
    // (`--low-mem`) the dependency trees are parsed again here, as the model
    // assembly does when it needs them; a `Summary` program (single-app) has
    // the workspace's alone.
    use crate::program::profile::DependencyBodies;
    let units = match ctx.profile().dependency_bodies {
        DependencyBodies::Summary => ctx.parsed().iter().collect(),
        DependencyBodies::OnDemand => {
            ctx.ensure_dep_bodies();
            ctx.all_units()
        }
        DependencyBodies::Keep => ctx.all_units(),
    };
    let mut facts = extract_source_facts(graph, &index, &units);
    facts.expression_callers = ctx.expression_callers();
    let surface = ctx.decl_surface();
    let recovered: HashSet<String> = pm.recovered_files.iter().cloned().collect();
    // The apps whose manifest names an `internalsVisibleTo` friend, loaded or
    // not (agent-tasks design §3.5: their `internal` routines are callable
    // from outside the program).
    let friended: HashSet<AppRef> = ctx
        .snapshot()
        .apps
        .iter()
        .filter(|u| !u.internals_visible_to.is_empty())
        .filter_map(|u| graph.apps.find(&u.id))
        .chain(
            graph
                .friends
                .iter()
                .filter(|(_, f)| !f.is_empty())
                .map(|(a, _)| *a),
        )
        .collect();
    sited_graph(
        &Inputs {
            graph,
            index: &index,
            surface: &surface,
            edges: body.edge_view(),
            facts: &facts,
            missing_obligations: &pm.coverage_contract.missing,
            recovered_files: &recovered,
            code_lost: !ctx.lost_files().is_empty(),
        },
        &friended,
        cancel,
    )
    .map(|mut g| {
        g.parse_errors = crate::snapshot::parse::name_recovered(&ctx.lost_files());
        g.apps_not_loaded = crate::engine::result_header::not_loaded(&program.loaded_apps());
        g
    })
}

/// [`export_from_program`], its errors naming the workspace as `workspace`.
fn export_as(
    program: &ResolvedProgram,
    workspace: &Path,
    keep_local_sources: Option<bool>,
) -> Result<ImpactGraph, String> {
    let pm = program.meta();
    let inputs = &pm.inputs;
    if pm.scope() != ProgramScope::CrossApp {
        return Err(format!(
            "the call-graph export needs a cross-app program build; this one is {:?}",
            pm.scope()
        ));
    }
    // The gate's identity rule (#73): `app.json` needs a non-empty string `id`.
    // Read from the input set the build read (#160 §4.3.3), so the id checked
    // is the id exported, with no second read. The job's view refuses such a
    // workspace before the build (ENG-256); this guards a direct caller, with
    // the same message.
    if inputs.app_id().is_none() {
        return Err(
            crate::engine::gate::workspace_diagnostics::workspace_layout_error(inputs)
                .unwrap_or_else(|| format!("{}: app.json has no string `id`", workspace.display())),
        );
    }
    let body = program.body();
    let ctx = &body.ctx;
    let graph = ctx.graph();
    let index = crate::program::resolve::index::ResolveIndex::build(graph);
    let mut facts = extract_source_facts(graph, &index, &ctx.all_units());
    facts.expression_callers = ctx.expression_callers();
    if crate::engine::census::enabled() {
        ctx.print_unplaced_expressions();
    }
    let surface = ctx.decl_surface();
    let recovered: HashSet<String> = pm.recovered_files.iter().cloned().collect();
    // §4.8: the apps loaded from local source, and their folders.
    let mut apps = program.loaded_apps();
    let local_roots: HashMap<String, String> = inputs
        .source_dependencies
        .as_ref()
        .map(|deps| {
            deps.iter()
                .map(|d| (d.guid(), d.root.to_string_lossy().replace('\\', "/")))
                .collect()
        })
        .unwrap_or_default();
    let mut any_local = false;
    for a in &mut apps {
        // ENG-1068: not a key of this schema, which bc-dev-mcp reads.
        if let Some(row) = a.as_object_mut() {
            row.remove("reason");
        }
        let local = matches!(
            a["source"].as_str(),
            Some("localApproximate" | "localVerified")
        );
        if local {
            any_local = true;
            let id = a["appId"].as_str().unwrap_or("").to_ascii_lowercase();
            if let Some(root) = local_roots.get(&id) {
                a["sourceRoot"] = json!(root);
            }
        }
    }
    let keep_local = keep_local_sources.unwrap_or(any_local);
    let projection = project::project_keeping(
        &Inputs {
            graph,
            index: &index,
            surface: &surface,
            edges: body.edge_view(),
            facts: &facts,
            missing_obligations: &pm.coverage_contract.missing,
            recovered_files: &recovered,
            code_lost: !ctx.lost_files().is_empty(),
        },
        keep_local,
    );

    // The dependency call sites (spec §4.3.2: over all edges, the dependency
    // callers' `CallSite` edges are exactly this set).
    let dependency_histogram =
        Histogram::of_edges(body.dependency_body_edges().iter().map(|ce| &ce.edge));
    let snap = ctx.snapshot();
    let ws = snap.apps.first();
    let meta = json!({
        "schema": SCHEMA,
        "version": VERSION,
        "engine": inputs.driver_version,
        "semantics": "may-execute",
        "workspace": {
            "appId": snap.workspace_app.guid.to_ascii_lowercase(),
            "name": snap.workspace_app.name,
            "publisher": snap.workspace_app.publisher,
            "version": snap.workspace_app.version,
            "runtime": ws.and_then(|u| u.compilation.runtime.clone()),
        },
        "apps": apps,
        "assumptions": ["opaqueCodeRunsNoObjectsById", "platformEntryPointsNotModelled"],
        // G13: node `line`/`endLine` are 1-based (prove/fingerprint anchors: 0).
        "lineBase": 1,
        "recoveredFiles": pm.recovered_files,
        "coverageHolds": crate::program::resolve::full::coverage_holds(&pm.coverage_contract),
        "counts": {
            "nodes": projection.nodes.len(),
            "edges": projection.edges.len(),
            "hubs": projection.hubs,
            "universalCallers": projection.universal_callers,
        },
        "histogram": {
            "primaryScoped": histogram_json(&pm.primary_histogram),
            "wholeProgram": histogram_json(&pm.histogram),
            "dependencyBodies": histogram_json(&dependency_histogram),
        },
    });
    if !crate::program::resolve::full::coverage_holds(&pm.coverage_contract)
        || forced_coverage_warning()
    {
        crate::engine::batch::output::job_line(format!(
            "al-sem graph: warning: the coverage contract does not hold ({} obligations without an edge); \
             their routines are linked to the universal hub",
            pm.coverage_contract.missing.len()
        ));
    }
    Ok(ImpactGraph {
        meta,
        nodes: projection.nodes,
        edges: projection.edges,
    })
}

/// #277 R8-5's seam, debug builds only: `ALSEM_TEST_GRAPH_COVERAGE_WARNING`
/// prints the coverage warning on any fixture (no fixture breaks the
/// contract), so a test can see graph's job line replayed per job (D7).
#[cfg(debug_assertions)]
fn forced_coverage_warning() -> bool {
    std::env::var_os("ALSEM_TEST_GRAPH_COVERAGE_WARNING").is_some()
}

#[cfg(not(debug_assertions))]
fn forced_coverage_warning() -> bool {
    false
}

fn histogram_json(h: &Histogram) -> Value {
    json!({
        "total": h.total,
        "resolvedSource": h.resolved_source,
        "resolvedCatalog": h.resolved_catalog,
        "resolvedAbiExternal": h.resolved_abi_external,
        "conditionalResolved": h.conditional_resolved,
        "honestDynamic": h.honest_dynamic,
        "honestEmpty": h.honest_empty,
        "unknown": h.unknown,
        "ambiguousResolved": h.ambiguous_resolved,
    })
}

/// The app part of an identity hash: guid and name (the guid can be empty).
pub(crate) fn app_identity(graph: &ProgramGraph, app: AppRef) -> (String, String) {
    let id = graph.apps.resolve(app);
    (id.guid.to_ascii_lowercase(), id.name.clone())
}

/// The apps loaded without source. A control add-in has no AL source, so an app with source has
/// its add-ins from its symbols too: that alone does not make it one.
pub(crate) fn apps_without_source(graph: &ProgramGraph) -> std::collections::BTreeSet<AppRef> {
    let of = |symbol_only: bool| {
        (graph.objects.iter())
            .filter(move |o| (o.tier == TrustTier::SymbolOnly) == symbol_only)
            .map(|o| o.id.app)
    };
    let with_source: HashSet<AppRef> = of(false).collect();
    of(true).filter(|a| !with_source.contains(a)).collect()
}

/// ENG-1099: the [`apps_without_source`] whose code may open a page: not one without any object that
/// holds code, such as Microsoft's empty `Application`, nor the platform's own `System`, which opens
/// no page of an app.
pub(crate) fn unread_page_openers(graph: &ProgramGraph) -> std::collections::BTreeSet<AppRef> {
    use al_syntax::ir::ObjectKind as K;
    let mut apps = apps_without_source(graph);
    apps.retain(|&a| {
        let guid = &graph.apps.resolve(a).guid;
        !(crate::dependencies::MS_PLATFORM_TIER.iter())
            .any(|(id, _)| al_syntax::eq_fold_identifier(guid, id))
            && graph.objects.iter().any(|o| {
                let code = !matches!(
                    o.id.kind,
                    K::Enum
                        | K::EnumExtension
                        | K::Interface
                        | K::ControlAddIn
                        | K::Entitlement
                        | K::PermissionSet
                        | K::PermissionSetExtension
                        | K::Profile
                );
                o.id.app == a && code
            })
    });
    apps
}

fn hash_id(prefix: &str, parts: &[&str]) -> String {
    let mut buf = String::new();
    for p in parts {
        crate::program::sig_fp::write_len_prefixed(&mut buf, p);
    }
    let h = blake3::hash(buf.as_bytes());
    let hex: String = h.as_bytes()[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{prefix}{hex}")
}

fn object_parts(app: &dyn Fn(AppRef) -> (String, String), o: &ObjectNodeId) -> [String; 4] {
    let (guid, name) = app(o.app);
    let key = match &o.key {
        ObjKey::Id(n) => format!("#{n}"),
        ObjKey::Name(s) => format!("${s}"),
    };
    [guid, name, object_kind_str(o.kind).to_string(), key]
}

fn kind_lc(k: Option<al_syntax::ir::ObjectKind>) -> String {
    k.map_or_else(
        || "any".to_string(),
        |k| object_kind_str(k).to_ascii_lowercase(),
    )
}

/// A node's wire id (see the module doc).
pub(crate) fn key_id(key: &Key, graph: &ProgramGraph) -> String {
    key_id_with(key, &|a| app_identity(graph, a))
}

/// [`key_id`] with each app's `(guid, name)` from `app` (the sited graph,
/// which outlives its program, keeps them in a table).
pub(crate) fn key_id_with(key: &Key, app: &dyn Fn(AppRef) -> (String, String)) -> String {
    match key {
        Key::Object(o) => {
            let p = object_parts(app, o);
            hash_id("o:", &[&p[0], &p[1], &p[2], &p[3]])
        }
        Key::Start(o, m) => {
            let p = object_parts(app, o);
            hash_id("s:", &[&p[0], &p[1], &p[2], &p[3], m])
        }
        Key::Routine(r) => {
            let p = object_parts(app, &r.object);
            let member = r.enclosing_member_lc.as_deref().unwrap_or("");
            let params = r.params_count.to_string();
            let sig = r.sig_fp.to_string();
            let mut parts: Vec<&str> = vec![
                &p[0], &p[1], &p[2], &p[3], member, &r.name_lc, &params, &sig,
            ];
            // ENG-20: a request page's own trigger hashes one more (length-prefixed) part,
            // so a dataitem or control NAMED `RequestPage` never shares its id; every other
            // id is unchanged.
            if r.request_page {
                parts.push("request-page");
            }
            hash_id("r:", &parts)
        }
        Key::Hub(h) => match h {
            Hub::Any => "h:any".to_string(),
            Hub::Name { name_lc, arity } => format!("h:name:{name_lc}/{arity}"),
            Hub::Run(k) => format!("h:run:{}", kind_lc(*k)),
            Hub::Record(op) => format!("h:record:{op}"),
            Hub::RecordEvents(op) => format!("h:record-events:{op}"),
            Hub::Callbacks(a) => {
                let (guid, name) = app(*a);
                format!("h:callbacks:{}", if guid.is_empty() { name } else { guid })
            }
        },
    }
}

/// A node row.
/// A source routine's StableRoutineId, minted as the model mints it
/// (`workspace.rs`'s routine loop): the stable object id, then the normalized
/// signature hash over the declared name, each parameter's type text and `var`
/// flag, and the return type, discriminated by the unescaped enclosing member.
/// `meta` and `node` carry those `RoutineDecl` fields verbatim.
pub(crate) fn stable_routine_id(
    graph: &crate::program::graph::ProgramGraph,
    r: &crate::program::node::RoutineNodeId,
    node: &crate::program::node_extract::RoutineNode,
    meta: &crate::program::resolve::decl_surface::RoutineMeta,
) -> String {
    let specs: Vec<crate::engine::ids::ParamSpec> = meta
        .params
        .iter()
        .map(|p| crate::engine::ids::ParamSpec {
            type_text: p.ty.as_deref().unwrap_or_default().to_string(),
            is_var: p.by_ref,
        })
        .collect();
    let hash = crate::engine::ids::normalized_signature_hash(
        &meta.name,
        &specs,
        node.return_type.as_deref(),
    );
    let member = meta
        .enclosing_member
        .as_deref()
        .map(crate::program::body::scope::unescape_al_identifier);
    let stable = crate::engine::ids::to_stable_routine_id_from_parts(
        &crate::engine::ids::to_stable_object_id(&crate::program::model::model_object_id(
            graph, &r.object,
        )),
        &hash,
        member.as_deref(),
        r.request_page,
    );
    // A split declaration's own id, as the model mints it
    // (`workspace::adopt_declaration_ids`).
    match graph.workspace_rows.declarations.base_of(r) {
        Some((_, suffix)) => format!("{stable}~{suffix}"),
        None => stable,
    }
}

pub(crate) fn render_node(
    key: &Key,
    id: &str,
    inp: &Inputs<'_>,
    hidden: &HashMap<crate::program::node::RoutineNodeId, Vec<&'static str>>,
) -> Node {
    let graph = inp.graph;
    let blank = Node {
        id: id.to_string(),
        kind: "Hub",
        app_id: None,
        object_type: None,
        object_id: None,
        object_name: None,
        member_name: None,
        member: None,
        stable_routine_id: None,
        arity: None,
        source_path: None,
        line: None,
        end_line: None,
        other_declarations: Vec::new(),
        dependency: None,
        symbol_only: None,
        synthetic: None,
        test: None,
        hidden_callers: Vec::new(),
        hub: None,
        hub_arg: None,
        universal: None,
        start: None,
    };
    let object_fields = |o: &ObjectNodeId, n: &mut Node| {
        let obj = graph
            .objects
            .binary_search_by(|x| x.id.cmp(o))
            .ok()
            .map(|i| &graph.objects[i]);
        n.app_id = Some(app_identity(graph, o.app).0);
        n.object_type = Some(object_kind_str(o.kind));
        n.object_id = obj.and_then(|x| x.declared_id).or(match o.key {
            ObjKey::Id(k) => Some(k),
            ObjKey::Name(_) => None,
        });
        n.object_name = Some(obj.map_or_else(
            || match &o.key {
                ObjKey::Id(k) => k.to_string(),
                ObjKey::Name(s) => s.to_string(),
            },
            |x| x.name.to_string(),
        ));
        n.dependency = Some(o.app != inp.edges.primary_app_ref);
        n.symbol_only = Some(obj.is_some_and(|x| x.tier == TrustTier::SymbolOnly));
    };
    match key {
        Key::Object(o) => {
            let mut n = Node {
                kind: "Object",
                ..blank
            };
            object_fields(o, &mut n);
            n
        }
        Key::Start(o, m) => {
            let mut n = Node {
                kind: "ObjectStart",
                start: Some(m.to_string()),
                ..blank
            };
            object_fields(o, &mut n);
            n
        }
        Key::Routine(r) => {
            let node = graph
                .routines
                .binary_search_by(|x| x.id.cmp(r))
                .ok()
                .map(|i| &graph.routines[i]);
            let mut n = Node {
                kind: if node.is_some_and(|x| x.is_trigger) {
                    "Trigger"
                } else {
                    "Method"
                },
                ..blank
            };
            object_fields(&r.object, &mut n);
            n.symbol_only = Some(node.is_some_and(|x| x.tier == TrustTier::SymbolOnly));
            n.arity = Some(r.params_count);
            n.member_name =
                Some(node.map_or_else(|| r.name_lc.to_string(), |x| x.name.to_string()));
            let meta = inp.surface.get_with_path(r);
            n.member = meta
                .and_then(|(m, _)| m.enclosing_member.as_ref().map(|s| s.to_string()))
                .or_else(|| r.enclosing_member_lc.as_ref().map(|s| s.to_string()));
            if let (Some((m, _)), Some(node)) = (meta, node)
                && n.symbol_only != Some(true)
            {
                n.stable_routine_id = Some(stable_routine_id(graph, r, node, m));
            }
            if let Some((m, path)) = meta
                && n.symbol_only != Some(true)
            {
                n.source_path = Some(path.to_string());
                n.line = Some(m.origin.start.row + 1);
                n.end_line = Some(m.origin.end.row + 1);
                if let Some(places) = inp.facts.declaration_places.get(r) {
                    let own = (path, m.origin.start.row + 1, m.origin.end.row + 1);
                    n.other_declarations = places
                        .iter()
                        .filter(|(p, l, e)| (p.as_str(), *l, *e) != own)
                        .map(|(p, l, e)| DeclarationPlace {
                            source_path: p.clone(),
                            line: *l,
                            end_line: *e,
                        })
                        .collect();
                }
            }
            if node.is_some_and(|x| {
                x.publisher_kind == Some(crate::program::resolve::event::PublisherKind::Platform)
            }) {
                n.synthetic = Some(true);
            }
            if inp.facts.routines.get(r).is_some_and(|f| f.test) {
                n.test = Some(true);
            }
            n.hidden_callers = hidden.get(r).cloned().unwrap_or_default();
            n
        }
        Key::Hub(h) => {
            let (class, arg) = match h {
                Hub::Any => ("any", None),
                Hub::Name { name_lc, arity } => ("name", Some(format!("{name_lc}/{arity}"))),
                Hub::Run(k) => ("run", Some(kind_lc(*k))),
                Hub::Record(op) => ("record", Some((*op).to_string())),
                Hub::RecordEvents(op) => ("record-events", Some((*op).to_string())),
                Hub::Callbacks(app) => ("callbacks", Some(app_identity(graph, *app).0)),
            };
            Node {
                hub: Some(class),
                hub_arg: arg,
                universal: matches!(h, Hub::Any).then_some(true),
                ..blank
            }
        }
    }
}
