//! L4 COMBINED GRAPH (R3a-1 Task 2) — faithful port of al-sem's
//! `buildCombinedGraph` (`src/engine/combined-graph.ts`) + the stable R3a-1
//! projection (`scripts/r3a1-projection.ts` `projectR3a1`).
//!
//! Two layers:
//!   1. `build_combined_graph` — the INTERNAL combined graph: resolved call edges
//!      → `CombinedEdge`s (kinds direct/method/codeunit-run/report-run/page-run/
//!      interface/implicit-trigger/dynamic), the bipartite event-dispatch edges
//!      (publisher→subscriber from the event graph), the to-less `UncertaintyEdge`s,
//!      and the typed `GraphEdge[]` (`typed_edges`). All ids INTERNAL.
//!   2. `project_r3a1` — projects the combined graph + the `tarjan_scc` result to
//!      the STABLE id form the R3a-1 vectors carry. SourceAnchors are DROPPED from
//!      typed edges (redundant by-reference copies already gated at R1a).
//!
//! The combined graph is built FROM the model's calls (incl. implicit-trigger
//! edges) + its event graph, both the program engine's. al-sem's
//! `model.callGraph` is the flat resolver edge list (event-dispatch dispatchKind
//! entries skipped here); the model's calls hold no event-dispatch CallEdges, so
//! event hops come SOLELY from the event graph — no double counting.

use std::collections::{HashMap, HashSet};

use super::scc::{Scc, SccResult};
use crate::engine::ids::to_stable_object_id;
use crate::program::body::features::PCallee;
use crate::program::model::calls::{CallEdge, CallTarget, ResolvedCalls};
use crate::program::model::events::{EventGraph, EventSymbol};
use crate::program::model::taxonomy::{DispatchKind, Resolution};
use crate::program::model::workspace::{Model, ModelEntities, ModelRoutine};

// ---------------------------------------------------------------------------
// Internal combined-graph model (NOT the serde projection shape). Ids INTERNAL.
// ---------------------------------------------------------------------------

/// A resolved routine → routine combined edge (internal-id form).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CombinedEdge {
    pub from: String,
    pub to: String,
    /// direct | method | codeunit-run | report-run | page-run | interface |
    /// implicit-trigger | event-dispatch | dynamic
    pub kind: String,
    pub callsite_id: Option<String>,
    pub operation_id: Option<String>,
    pub event_id: Option<String>,
    pub subscriber_app_id: Option<String>,
    pub resolution: String,
    /// `Some` only on `event-dispatch` edges (#107 Design 2).
    pub dispatch: Option<DispatchMeta>,
}

/// How an `event-dispatch` edge may run (#107 Design 2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DispatchMeta {
    /// The subscription may be skipped (`EventEdge::conditional`).
    pub conditional: bool,
    /// The event is isolated (`EventSymbol::isolated == Some(true)`): a failing
    /// subscriber's database work is rolled back and the publisher continues.
    pub isolated: bool,
}

/// An uncertainty attached to a routine whose call site had no resolved target.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UncertaintyEdge {
    pub from: String,
    pub uncertainty: Uncertainty,
}

/// The discriminated Uncertainty — kind + its single id reference (+ interfaceName
/// for interface-open-world). Only the R3a-1-reachable variants are modelled.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Uncertainty {
    pub kind: String,
    pub callsite_id: Option<String>,
    pub operation_id: Option<String>,
    pub routine_id: Option<String>,
    pub interface_name: Option<String>,
}

/// A typed `GraphEdge` (internal-id form). One flat struct over the discriminated
/// union — only the fields legal for `kind` are populated (mirrors the TS union).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TypedEdge {
    pub kind: String,
    pub from: String,
    pub to: Option<String>,
    pub callsite_id: Option<String>,
    pub operation_id: Option<String>,
    pub event_id: Option<String>,
    pub receiver_type: Option<String>,
    pub interface_name: Option<String>,
    pub candidate_count: Option<usize>,
    pub target_object: Option<String>,
    pub object_type: Option<String>,
    pub target_id_source: Option<ValueSource>,
    /// `implicit-trigger` only: the trigger routine's name (`OnValidate`,
    /// `OnInsert`, …). `None` on every other kind.
    pub trigger_kind: Option<String>,
    /// `implicit-trigger`: whether the trigger fires every time its record
    /// operation executes ([`trigger_fires`]). B6 round 2: on an
    /// `object-run-resolved` or `variable-typed-call` edge, `Maybe` when the
    /// run may finish without running the target trigger
    /// (`resolver::run_trigger_may_not_run`). `None` on every other edge.
    pub fires: Option<TriggerFires>,
    /// ENG-762: the edge's site (its call site, else its record operation) lies in an arm of a
    /// catalogued configured dispatch (`ResolvedCalls::configured`): it runs only when a
    /// configuration row picks the arm. Always `false` on an `event-dispatch` or
    /// `test-handler` edge (no site of the caller's). Never serialized ([`PTypedEdge`] has no
    /// such field).
    pub configured: bool,
}

/// Whether a combined/typed edge kind runs an event SUBSCRIBER: a
/// publisher's `event-dispatch` edge, or (F1) a record operation's
/// `table-event` edge to a platform table event's subscriber. The walkers that
/// leave event fan-out to another detector skip both.
#[must_use]
pub fn is_subscriber_edge(kind: &str) -> bool {
    // ENG-691: a builtin's `platform-event` edge runs a subscriber too.
    matches!(kind, "event-dispatch" | "table-event" | "platform-event")
}

/// Whether an `implicit-trigger` edge's trigger runs every time its record
/// operation executes. The op's own control context applies on top of this.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum TriggerFires {
    /// `Validate`/`Rename`, or `Insert`/`Modify`/`Delete` with a literal-`true`
    /// RunTrigger.
    Always,
    /// A non-literal RunTrigger, or a bulk `ModifyAll`/`DeleteAll` (once per
    /// matching row, and the row set may be empty).
    Maybe,
}

/// The `fires` of a trigger edge from record operation `op` (any case) with
/// literal RunTrigger `run_trigger`. A literal `false` (or no argument) gives no
/// edge at all; the resolver already omits it, so it is not decided here.
#[must_use]
pub fn trigger_fires(op: &str, run_trigger: Option<bool>) -> TriggerFires {
    match op.to_ascii_lowercase().as_str() {
        "validate" | "rename" => TriggerFires::Always,
        "insert" | "modify" | "delete" if run_trigger == Some(true) => TriggerFires::Always,
        _ => TriggerFires::Maybe,
    }
}

/// A ValueSource (internal form — table-field tableId is INTERNAL until projected).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ValueSource {
    Literal {
        value: String,
    },
    Enum {
        enum_name: String,
        member: Option<String>,
    },
    TableField {
        table_id: String,
        field_name: String,
    },
    Expression,
    Unknown,
}

/// The internal combined graph: the Primary payload ([`PrimaryGraph`]: the
/// assembled edges, uncertainty edges and the sorted node list) plus the typed
/// edges (the Cone payload). It derefs to its [`PrimaryGraph`], so a reader of
/// the Primary payload takes `&PrimaryGraph` and accepts either.
/// [`crate::engine::l4::exec_relation::ExecRelation::new`] splits it (#160
/// step 11b §4.4).
#[derive(Clone, PartialEq, Eq)]
pub struct CombinedGraph {
    pub primary: PrimaryGraph,
    /// Typed edges in emission order.
    pub typed_edges: Vec<TypedEdge>,
}

impl std::ops::Deref for CombinedGraph {
    type Target = PrimaryGraph;
    fn deref(&self) -> &PrimaryGraph {
        &self.primary
    }
}

impl std::ops::DerefMut for CombinedGraph {
    fn deref_mut(&mut self) -> &mut PrimaryGraph {
        &mut self.primary
    }
}

/// The Primary payload (#160 step 11b §4.4): primary callers' call edges plus
/// event dispatch, keyed by caller, and their uncertainty edges. No typed edges:
/// a reader of [`crate::engine::l4::exec_relation::ExecRelation::primary`]
/// cannot read the Cone payload.
#[derive(Clone, PartialEq, Eq)]
pub struct PrimaryGraph {
    /// Sorted internal routine ids, each once (a collided id's rows are one
    /// node, #160 step 11b §4.6).
    pub nodes: Vec<String>,
    /// from-id → its edgeSortKey-sorted edge list.
    pub edges_by_from: HashMap<String, Vec<CombinedEdge>>,
    /// First-appearance order of `from` keys in the `edges` array (call-graph
    /// emission order, then event-dispatch). Mirrors al-sem JS `Map` insertion
    /// order so that d17's sample-selection iterates `edgesByFrom` in the SAME
    /// order: `for (const [, edges] of graph.edgesByFrom)`. Needed when ≥2
    /// primary callers reach the same dep — the first one in emission order wins.
    pub edges_from_order: Vec<String>,
    /// Sorted (uncertaintySortKey) uncertainty edges.
    pub uncertainty_edges: Vec<UncertaintyEdge>,
    /// #160 step 11b §4.6 (`site_pick`): for every call site of a COLLIDED id,
    /// the callee of its LAST OWNING row's first targeted call edge (`None` when
    /// that row's site has none). Empty when no id is collided; a single-row
    /// id's sites are never here.
    pub collided_site_callee: HashMap<String, Option<String>>,
}

// ---------------------------------------------------------------------------
// Sort keys (al-sem `edgeSortKey` / `uncertaintySortKey`). Byte-order compare.
// ---------------------------------------------------------------------------

/// `edgeSortKey(e)` = `${kind}|${callsiteId ?? operationId ?? eventId ?? ""}|${to}`.
pub fn edge_sort_key(e: &CombinedEdge) -> String {
    let mid = e
        .callsite_id
        .clone()
        .or_else(|| e.operation_id.clone())
        .or_else(|| e.event_id.clone())
        .unwrap_or_default();
    format!("{}|{}|{}", e.kind, mid, e.to)
}

/// `uncertaintySortKey(ue)` = `${from}|${u.kind}|${ref}` where ref is the
/// callsiteId, else operationId, else routineId.
fn uncertainty_sort_key(ue: &UncertaintyEdge) -> String {
    let u = &ue.uncertainty;
    let r = u
        .callsite_id
        .clone()
        .or_else(|| u.operation_id.clone())
        .or_else(|| u.routine_id.clone())
        .unwrap_or_default();
    format!("{}|{}|{}", ue.from, u.kind, r)
}

// ---------------------------------------------------------------------------
// Edge-kind / object-run helpers (al-sem `EDGE_KINDS` / `OBJECT_RUN_KINDS` etc.).
// ---------------------------------------------------------------------------

/// Enum-typed: CallEdge dispatch kinds that become resolved combined edges.
fn is_edge_kind_enum(kind: DispatchKind) -> bool {
    matches!(
        kind,
        DispatchKind::Direct
            | DispatchKind::Method
            | DispatchKind::CodeunitRun
            | DispatchKind::ReportRun
            | DispatchKind::PageRun
            | DispatchKind::Interface
            | DispatchKind::ImplicitTrigger
            | DispatchKind::Dynamic
            | DispatchKind::TableEvent
            // ENG-691: followed like calls (the solver, touches up).
            | DispatchKind::PlatformEvent
            | DispatchKind::TestHandler
    )
}

/// CallGraph dispatchKinds that become resolved routine→routine combined edges
/// (when `to` is set). Mirrors al-sem `EDGE_KINDS`.
// Currently unreferenced (al-sem is retired); kept as edge-classification domain
// logic for the L4 combined-graph design. Remove if a redesign supersedes it.
#[allow(dead_code)]
fn is_edge_kind(kind: &str) -> bool {
    matches!(
        kind,
        "direct"
            | "method"
            | "codeunit-run"
            | "report-run"
            | "page-run"
            | "interface"
            | "implicit-trigger"
            | "dynamic"
    )
}

/// The object-run dispatch kinds that map to typed GraphEdge object-run variants.
fn is_object_run_kind(kind: &str) -> bool {
    matches!(kind, "codeunit-run" | "page-run" | "report-run")
}

/// ENG-464: whether [`build_typed_edges`] gives a TARGETED call edge `ce` a typed edge: the one
/// gate of its targeted branch (it emits an edge for each kind allowed here). Edges keyed by a
/// record operation (implicit trigger, table event) are typed apart, always. Every other targeted
/// edge (a `Maybe` method edge: a table procedure beside the platform method it shadows; any
/// other method resolution; a `Resolved` interface edge; `Dynamic`, `Builtin`, `Unresolved` with
/// a target) has no typed edge, so no cone and no physical-write reader sees its callee.
pub(crate) fn typed_cone_carries(ce: &CallEdge) -> bool {
    match ce.dispatch_kind {
        DispatchKind::ImplicitTrigger | DispatchKind::TableEvent | DispatchKind::Direct => true,
        // ENG-691: typed apart, always (`platform-event`, `test-handler`).
        DispatchKind::PlatformEvent | DispatchKind::TestHandler => true,
        DispatchKind::Method => ce.resolution == Resolution::Resolved,
        DispatchKind::Interface => ce.resolution == Resolution::Maybe,
        k => dispatch_kind_to_object_type(k.as_str()).is_some(),
    }
}

/// Map a call-graph dispatchKind to the GraphEdge objectType field.
fn dispatch_kind_to_object_type(kind: &str) -> Option<&'static str> {
    match kind {
        "codeunit-run" => Some("Codeunit"),
        "page-run" => Some("Page"),
        "report-run" => Some("Report"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// build_combined_graph — the CombinedEdge / UncertaintyEdge / typed-edge build.
// ---------------------------------------------------------------------------

/// Build the combined graph over a resolved workspace + its call graph + event
/// graph. al-sem's `buildCombinedGraph` reads `model.callGraph` (the flat edge
/// list) + `model.eventGraph`; we pass the equivalent `resolved.edges` +
/// `event_graph` + `routines` (for the node list).
pub fn build_combined_graph(
    workspace: &ModelEntities,
    resolved: &ResolvedCalls,
    event_graph: &EventGraph,
) -> CombinedGraph {
    crate::engine::perf_trace::counter_delta("build.combined_graph", 1);
    // ENG-835: the kept edges; over a cut model that is the cut graph, by design (the
    // dependency half reaches the cone through `ExecRelation`, never through here).
    assemble(
        workspace,
        resolved.kept_edges(),
        event_graph,
        &resolved.configured,
    )
}

/// The combined graph over `call_edges` and `event_graph`, uncounted: the one
/// assembler behind [`build_combined_graph`] (the cut graph: cross-app, the
/// ordering cell's until the #161 follow-up; single-app, where it equals the
/// cone graph, prove, fingerprint and diff) and
/// [`crate::engine::l4::exec_relation::ExecRelation::new`] (#160 step 4). It
/// reads only the call edges, the event graph and the configured sites
/// (ENG-762: they mark the typed edges), never the rest of a `ResolvedCalls`.
pub(crate) fn assemble(
    workspace: &ModelEntities,
    call_edges: &[CallEdge],
    event_graph: &EventGraph,
    configured: &crate::program::model::calls::ConfiguredSites,
) -> CombinedGraph {
    let mut edges: Vec<CombinedEdge> = Vec::new();
    let mut uncertainty_edges: Vec<UncertaintyEdge> = Vec::new();

    // #160 step 11b §4.6: a collided id's call sites belong to their LAST
    // OWNING row (class P): R1b's one interface uncertainty per site and
    // `site_pick`'s callee come from that row only.
    let rows = crate::program::model::projection::RowsOfId::build(&workspace.routines);
    let owners = crate::program::model::projection::site_owners(&rows, &workspace.routines);
    let owns = |ce: &CallEdge| {
        owners
            .get(ce.callsite_id.as_str())
            .is_none_or(|&o| o == ce.from_ix)
    };
    // Which callee a collided site reads: among the edges of its LAST owning
    // row (`from_ix`), the FIRST with a target in `call_edges` order, i.e. the
    // adapter's emission order (a multi-target interface site is emitted sorted
    // by target id), the same within-row policy as R9. `None` when that row's
    // site has no targeted edge (the slot is filled once, never overwritten).
    let mut collided_site_callee: HashMap<String, Option<String>> =
        owners.keys().map(|cs| ((*cs).to_string(), None)).collect();

    // Interface callsites that already received an "interface-open-world" uncertainty
    // (emit exactly once per callsite even with multiple "maybe" edges).
    let mut interface_open_world_emitted: HashSet<String> = HashSet::new();
    // ENG-679: sites that received a METHOD_MAYBE_NOT_FOLLOWED uncertainty.
    let mut method_maybe_emitted: HashSet<String> = HashSet::new();
    // #264: interface sites closed over closed enums in EVERY row (the shared
    // rule, also the snapshot's): a closed candidate set, no open world.
    let closed_sites = crate::program::model::calls::closed_interface_sites(call_edges);

    // --- call-derived edges + uncertainty records ---
    for ce in call_edges {
        // ENG-691: a platform-event edge shares its builtin's call-site id, but its subscriber
        // is no callee of the site.
        let one = match &ce.target {
            CallTarget::One(to) => Some(to),
            // No edge of this graph: a candidate's effects are not certain ones of the caller. The
            // uncertainty below stands for the call.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        };
        if one.is_some()
            && ce.dispatch_kind != DispatchKind::PlatformEvent
            && owners.get(ce.callsite_id.as_str()) == Some(&ce.from_ix)
            && let Some(slot @ None) = collided_site_callee.get_mut(&ce.callsite_id)
        {
            *slot = one.cloned();
        }
        // ENG-1227: an opened table event. The open edge of its operation makes the uncertainty.
        if one.is_none() && ce.dispatch_kind == DispatchKind::TableEvent {
            continue;
        }
        // event-dispatch dispatchKind never appears in the model's calls; al-sem
        // skips it here regardless (event hops come from the event graph), so no
        // check is needed.
        if let Some(to) = one {
            // ENG-464: the unknown-code rule counts a site with a targeted edge as resolved, and
            // the reach follows these combined edges: a targeted edge must become one.
            debug_assert!(
                is_edge_kind_enum(ce.dispatch_kind),
                "a targeted edge has an edge kind: {ce:?}"
            );
            if is_edge_kind_enum(ce.dispatch_kind) {
                // F1: a table-event edge names its platform event and whether
                // the subscription may be skipped; never isolated.
                let te = ce.table_event.as_ref();
                edges.push(CombinedEdge {
                    from: ce.from.clone(),
                    to: to.clone(),
                    kind: ce.dispatch_kind.as_str().to_string(),
                    callsite_id: Some(ce.callsite_id.clone()),
                    operation_id: Some(ce.operation_id.clone()),
                    event_id: te.map(|t| t.event_id.clone()),
                    subscriber_app_id: None,
                    resolution: ce.resolution.as_str().to_string(),
                    dispatch: te.map(|t| DispatchMeta {
                        conditional: t.conditional,
                        isolated: false,
                    }),
                });
            }
            // ENG-679: a method edge that may bind a table procedure: no typed
            // edge, so a coverage hole, once, from the site's (last owning) row.
            if ce.dispatch_kind == DispatchKind::Method
                && ce.resolution == Resolution::Maybe
                && owns(ce)
                && method_maybe_emitted.insert(ce.callsite_id.clone())
            {
                uncertainty_edges.push(UncertaintyEdge {
                    from: ce.from.clone(),
                    uncertainty: Uncertainty {
                        kind: METHOD_MAYBE_NOT_FOLLOWED.to_string(),
                        callsite_id: Some(ce.callsite_id.clone()),
                        operation_id: None,
                        routine_id: None,
                        interface_name: None,
                    },
                });
            }
            // Resolved interface dispatch ("maybe"): open-world uncertainty, once,
            // from the site's (last owning) row.
            if ce.dispatch_kind == DispatchKind::Interface
                && owns(ce)
                && !closed_sites.contains(ce.callsite_id.as_str())
                && !interface_open_world_emitted.contains(&ce.callsite_id)
            {
                interface_open_world_emitted.insert(ce.callsite_id.clone());
                let interface_name = ce
                    .dispatch_meta
                    .as_ref()
                    .map(|dm| dm.interface_name.clone())
                    .unwrap_or_default();
                uncertainty_edges.push(UncertaintyEdge {
                    from: ce.from.clone(),
                    uncertainty: Uncertainty {
                        kind: "interface-open-world".to_string(),
                        callsite_id: Some(ce.callsite_id.clone()),
                        operation_id: None,
                        routine_id: None,
                        interface_name: Some(interface_name),
                    },
                });
            }
            continue;
        }
        // to-less edge → typed uncertainty on the `from` routine.
        if ce.dispatch_kind == DispatchKind::ImplicitTrigger {
            // ENG-06: a record operation whose table is not known (the
            // adapter's `open_record_edge`), keyed by the operation.
            if ce.resolution
                == Resolution::Unknown(
                    crate::program::model::calls::UnknownReason::RecordTableUnresolved,
                )
            {
                uncertainty_edges.push(UncertaintyEdge {
                    from: ce.from.clone(),
                    uncertainty: simple_uncertainty_op(RECORD_TABLE_UNRESOLVED, &ce.operation_id),
                });
            }
            if ce.resolution
                == Resolution::Unknown(
                    crate::program::model::calls::UnknownReason::PageSaveUndecided,
                )
            {
                uncertainty_edges.push(UncertaintyEdge {
                    from: ce.from.clone(),
                    uncertainty: simple_uncertainty_cs(PAGE_SAVE_UNDECIDED, &ce.callsite_id),
                });
            }
            continue;
        }
        // ENG-382: an undecided site is unknown code of its own kind, keyed by the site.
        if ce.resolution
            == Resolution::Unknown(crate::program::model::calls::UnknownReason::BindingUndecided)
        {
            uncertainty_edges.push(UncertaintyEdge {
                from: ce.from.clone(),
                uncertainty: simple_uncertainty_cs(BINDING_UNDECIDED, &ce.callsite_id),
            });
            continue;
        }
        if ce.dispatch_kind == DispatchKind::Interface {
            // Zero-impl interface dispatch → "interface-open-world". No
            // closed-site check here (#264): a to-less edge is an implementer
            // outside the model, so the open world is right whatever the closed
            // set says.
            if owns(ce) && !interface_open_world_emitted.contains(&ce.callsite_id) {
                interface_open_world_emitted.insert(ce.callsite_id.clone());
                let interface_name = ce
                    .dispatch_meta
                    .as_ref()
                    .map(|dm| dm.interface_name.clone())
                    .unwrap_or_default();
                uncertainty_edges.push(UncertaintyEdge {
                    from: ce.from.clone(),
                    uncertainty: Uncertainty {
                        kind: "interface-open-world".to_string(),
                        callsite_id: Some(ce.callsite_id.clone()),
                        operation_id: None,
                        routine_id: None,
                        interface_name: Some(interface_name),
                    },
                });
            }
        } else if ce.dispatch_kind == DispatchKind::Dynamic {
            uncertainty_edges.push(UncertaintyEdge {
                from: ce.from.clone(),
                uncertainty: simple_uncertainty_op("dynamic-dispatch", &ce.operation_id),
            });
        } else if ce.resolution == Resolution::Ambiguous {
            uncertainty_edges.push(UncertaintyEdge {
                from: ce.from.clone(),
                uncertainty: simple_uncertainty_cs("ambiguous-overload", &ce.callsite_id),
            });
        } else if ce.resolution == Resolution::MemberNotFound {
            uncertainty_edges.push(UncertaintyEdge {
                from: ce.from.clone(),
                uncertainty: simple_uncertainty_cs("member-not-found", &ce.callsite_id),
            });
        } else if ce.resolution == Resolution::ExternalTarget {
            uncertainty_edges.push(UncertaintyEdge {
                from: ce.from.clone(),
                uncertainty: simple_uncertainty_cs("external-target", &ce.callsite_id),
            });
        } else if ce.resolution == Resolution::Builtin {
            // Recognized global builtin — known terminal, no uncertainty.
        } else {
            uncertainty_edges.push(UncertaintyEdge {
                from: ce.from.clone(),
                uncertainty: simple_uncertainty_cs("unresolved-call", &ce.callsite_id),
            });
        }
    }

    // --- event-dispatch edges: publisher routine → subscriber routine ---
    let mut subs_by_event: HashMap<String, Vec<&crate::program::model::events::EventEdge>> =
        HashMap::new();
    for ee in &event_graph.edges {
        subs_by_event
            .entry(ee.event_id.clone())
            .or_default()
            .push(ee);
    }
    for sym in &event_graph.events {
        let Some(publisher_routine_id) = &sym.publisher_routine_id else {
            continue;
        };
        if let Some(list) = subs_by_event.get(&sym.id) {
            for ee in list {
                if ee.mixed_readings {
                    super::summary_runner::summaries_census::mixed_readings();
                }
                edges.push(CombinedEdge {
                    from: publisher_routine_id.clone(),
                    to: ee.subscriber_routine_id.clone(),
                    kind: "event-dispatch".to_string(),
                    callsite_id: None,
                    operation_id: None,
                    event_id: Some(sym.id.clone()),
                    subscriber_app_id: Some(ee.subscriber_app_id.clone()),
                    resolution: ee.resolution.clone(),
                    dispatch: Some(DispatchMeta {
                        conditional: ee.conditional,
                        isolated: sym.isolated == Some(true),
                    }),
                });
            }
        }
    }

    // --- unreadable [EventSubscriber]s: a coverage gap wherever one may apply ---
    unreadable_subscriber_gaps(workspace, event_graph, &mut uncertainty_edges);
    // --- a call that holds an `#if`: only one build's call is followed ---
    for r in &workspace.routines {
        let varying = r
            .call_sites
            .iter()
            .filter(|cs| !cs.varying_names().is_empty());
        uncertainty_edges.extend(varying.map(|cs| UncertaintyEdge {
            from: r.id.clone(),
            uncertainty: simple_uncertainty_cs(CALL_VARIES_BY_BUILD, &cs.id),
        }));
    }
    // --- an `#if` inside a statement: only one build's statement is read ---
    let varying = workspace
        .routines
        .iter()
        .filter(|r| r.varying_line.is_some());
    uncertainty_edges.extend(varying.map(|r| UncertaintyEdge {
        from: r.id.clone(),
        uncertainty: Uncertainty {
            kind: STATEMENT_VARIES_BY_BUILD.to_string(),
            callsite_id: None,
            operation_id: None,
            routine_id: None,
            interface_name: None,
        },
    }));
    // --- a routine whose names may mean something else (ENG-1186, ENG-1201) ---
    let varying = (workspace.routines.iter()).filter_map(|r| Some((r, r.names_vary?)));
    uncertainty_edges.extend(varying.map(|(r, why)| UncertaintyEdge {
        from: r.id.clone(),
        uncertainty: Uncertainty {
            kind: why.kind().to_string(),
            callsite_id: None,
            operation_id: None,
            routine_id: None,
            interface_name: None,
        },
    }));
    // --- code the parser lost: a coverage gap wherever it may run ---
    source_lost_gaps(workspace, &event_graph.lost_code, &mut uncertainty_edges);
    // --- a run of an object whose expressions al-sem does not follow (ENG-312 4b) ---
    expression_run_gaps(
        workspace,
        call_edges,
        &event_graph.expression_runs,
        &mut uncertainty_edges,
    );

    // --- assemble: sorted nodes, sorted per-from edge lists, sorted uncertainties ---
    let mut nodes: Vec<String> = workspace.routines.iter().map(|r| r.id.clone()).collect();
    nodes.sort();
    // A collided id is one node (class K, #160 step 11b §4.6): its rows are one
    // routine to every reader (the reverse graph, r3a1, d2, the cone, the SCCs).
    nodes.dedup();

    let mut edges_by_from: HashMap<String, Vec<CombinedEdge>> = HashMap::new();
    // Track the first-appearance order of `from` keys (mirrors al-sem JS Map insertion
    // order: `for (const e of edges) edgesByFrom.set(e.from, ...)` where Set preserves
    // insertion order). Used by d17 to select the first sample in emission order.
    let mut edges_from_order: Vec<String> = Vec::new();
    for e in edges {
        if !edges_by_from.contains_key(&e.from) {
            edges_from_order.push(e.from.clone());
        }
        edges_by_from.entry(e.from.clone()).or_default().push(e);
    }
    for (from, list) in &mut edges_by_from {
        if rows.is_collided(from) {
            // Class U, collided (#160 step 11b §4.6): the full-value union,
            // ordered by the sort key, then the full value.
            *list = crate::program::model::projection::union_by_value(
                vec![std::mem::take(list)],
                edge_sort_key,
            );
        } else {
            list.sort_by_key(edge_sort_key);
        }
    }

    uncertainty_edges.sort_by_key(uncertainty_sort_key);
    // Class U, collided: the key starts with `from`, so one id's uncertainties
    // are one run; a collided id's run is ordered by the full value on a key tie
    // and equal items collapse.
    let mut i = 0;
    while i < uncertainty_edges.len() {
        let from = &uncertainty_edges[i].from;
        let j = i + uncertainty_edges[i..]
            .iter()
            .take_while(|u| &u.from == from)
            .count();
        if rows.is_collided(from) {
            uncertainty_edges[i..j].sort_by(|a, b| {
                uncertainty_sort_key(a)
                    .cmp(&uncertainty_sort_key(b))
                    .then_with(|| a.cmp(b))
            });
        }
        i = j;
    }
    uncertainty_edges.dedup_by(|a, b| a == b && rows.is_collided(&a.from));

    let typed_edges = build_typed_edges(workspace, call_edges, event_graph, &rows, configured);

    CombinedGraph {
        primary: PrimaryGraph {
            nodes,
            edges_by_from,
            edges_from_order,
            uncertainty_edges,
            collided_site_callee,
        },
        typed_edges,
    }
}

fn simple_uncertainty_cs(kind: &str, callsite_id: &str) -> Uncertainty {
    Uncertainty {
        kind: kind.to_string(),
        callsite_id: Some(callsite_id.to_string()),
        operation_id: None,
        routine_id: None,
        interface_name: None,
    }
}

/// The uncertainty kind of a dispatch an `[EventSubscriber]` the engine cannot
/// read may be part of. Every answer that reaches such a dispatch is `unknown`
/// on it, never a definite `no` (engine limits B2).
pub(crate) const UNREADABLE_SUBSCRIBER: &str = "unreadable-event-subscriber";

/// The uncertainty kind of a record operation that can fire a table trigger,
/// or a `FieldRef.Validate`, whose table or field is not known (ENG-06): it may
/// run any table's triggers and table events, so every answer through it is
/// `unknown`, never a definite `no`.
pub(crate) const RECORD_TABLE_UNRESOLVED: &str = "record-table-unresolved";

/// ENG-1126: the uncertainty kind of a page that saves its row from code where it is not known
/// whether the row has an unsaved change (`UnknownReason::PageSaveUndecided`).
pub(crate) const PAGE_SAVE_UNDECIDED: &str = "page-save-undecided";

/// The uncertainty kind of a call site whose spelling names a platform call the
/// resolver could not bind (ENG-382, `UnknownReason::BindingUndecided`): the
/// platform call or an unknown user procedure, so unknown code at the site. Also
/// the coverage reason (every uncertainty kind is a coverage hole) and the
/// blocker and note readers print.
pub const BINDING_UNDECIDED: &str = "binding-undecided";

/// ENG-679: the uncertainty kind of a targeted method call that may bind a table
/// procedure beside the platform method it shadows (`Maybe`, ENG-173). The typed
/// cone does not follow it ([`typed_cone_carries`]), so its callee's effects and
/// gaps are in no cone: a coverage hole, never a complete cone. The solver follows
/// the edge itself, so it keeps the kind off callers
/// ([`super::db_effect_solver::is_callsite_local_kind`]).
pub const METHOD_MAYBE_NOT_FOLLOWED: &str = "method-maybe-not-followed";

/// ENG-1026: the uncertainty kind of a call that holds an `#if`
/// ([`crate::program::body::features::PCallSite::varying_names`]): al-sem reads one call there,
/// another build may make another, so what it runs is never fully known.
pub const CALL_VARIES_BY_BUILD: &str = "call-varies-by-build";

/// ENG-78: the uncertainty kind of a routine with an `#if` inside a statement
/// ([`crate::program::model::workspace::ModelRoutine::varying_line`]): al-sem reads one arm, another
/// build may take another branch there, set another value or call something else.
pub const STATEMENT_VARIES_BY_BUILD: &str = "statement-varies-by-build";
/// The uncertainty kind of a routine that may run, or be, code the parser lost
/// (ENG-593, [`crate::program::model::events::LostCode`]).
pub const SOURCE_LOST: &str = "source-lost";

/// ENG-312 4b: the uncertainty kind of a site that runs an object with an expression
/// outside a routine (a field's source, a property value) that may call code: al-sem
/// does not follow those expressions into what they call.
pub const EXPRESSION_NOT_FOLLOWED: &str = "expression-not-followed";

/// ENG-312 4b: an [`EXPRESSION_NOT_FOLLOWED`] uncertainty on each site that runs an object of
/// [`EventGraph::expression_runs`].
fn expression_run_gaps(
    workspace: &ModelEntities,
    call_edges: &[CallEdge],
    runs: &std::collections::BTreeSet<(String, String)>,
    uncertainty_edges: &mut Vec<UncertaintyEdge>,
) {
    let sites = sites_running(workspace, call_edges, runs);
    uncertainty_edges.extend(sites.into_iter().map(|ce| UncertaintyEdge {
        from: ce.from.clone(),
        uncertainty: Uncertainty {
            kind: EXPRESSION_NOT_FOLLOWED.to_string(),
            callsite_id: Some(ce.callsite_id.clone()),
            operation_id: None,
            routine_id: None,
            interface_name: None,
        },
    }));
}

/// The sites that run (statically, resolved or with no trigger) an object of `runs`, keyed as
/// [`EventGraph::expression_runs`], once per routine and site.
pub(crate) fn sites_running<'e>(
    workspace: &ModelEntities,
    call_edges: &'e [CallEdge],
    runs: &std::collections::BTreeSet<(String, String)>,
) -> Vec<&'e CallEdge> {
    use al_syntax::IdentifierFoldExt;
    let mut out = Vec::new();
    if runs.is_empty() {
        return out;
    }
    // The edge names its target in both forms (`Page.Run(Page::X)` has no `ObjectRun`
    // callee): a run with no trigger keeps the object in `external_type_ref`, a resolved
    // run lands on a trigger of the object or of an extension of it.
    use crate::program::model::workspace::ModelObject;
    use crate::program::resolve::dataset::ObjectStart;
    // Every row of an id: copies of an extension can have different bases (ENG-1186).
    let mut by_id: HashMap<&str, Vec<&ModelObject>> = HashMap::new();
    for o in &workspace.objects {
        by_id.entry(o.id.as_str()).or_default().push(o);
    }
    // A quoted name's `""` is unescaped on some paths and not on others; the key unescapes.
    let key = |kind: &str, name: &str| {
        (
            kind.fold_identifier(),
            name.replace("\"\"", "\"").fold_identifier(),
        )
    };
    // By name and by number: `extends 50110` and `SourceTable = 18` name a number. Every object of
    // it: which of two pages of one name an extension extends isn't asked here (ENG-1201).
    let mut by_key: HashMap<(String, String), Vec<&ModelObject>> = HashMap::new();
    for o in &workspace.objects {
        (by_key.entry(key(&o.object_type, &o.name)).or_default()).push(o);
        if o.object_number != 0 {
            let number = key(&o.object_type, &o.object_number.to_string());
            by_key.entry(number).or_default().push(o);
        }
    }
    let object_of: HashMap<&str, &str> = workspace
        .routines
        .iter()
        .map(|r| (r.id.as_str(), r.object_id.as_str()))
        .collect();
    // The object's own expressions, by name or number, and its source table's (a
    // field's `CaptionClass` runs when the page shows the field).
    let keys_of = |o: &ModelObject| -> Vec<(String, String)> {
        let mut out = vec![key(&o.object_type, &o.name)];
        if o.object_number != 0 {
            out.push(key(&o.object_type, &o.object_number.to_string()));
        }
        if let Some(table) = &o.source_table_name {
            let k = key("Table", table);
            match by_key.get(&k) {
                Some(ts) => out.extend(ts.iter().map(|t| key("Table", &t.name))),
                None => out.push(k),
            }
        }
        out
    };
    let named = |k: (String, String)| -> Vec<(String, String)> {
        match by_key.get(&k) {
            Some(found) => found.iter().flat_map(|o| keys_of(o)).collect(),
            None => vec![k],
        }
    };
    let mut seen: HashSet<(&str, &str)> = HashSet::new();
    for ce in call_edges {
        // A variable's run (`PageVar.RunModal()`) is a `Method` edge that starts its object.
        if !is_object_run_kind(ce.dispatch_kind.as_str()) && ce.starts_object == ObjectStart::No {
            continue;
        }
        let one = match &ce.target {
            CallTarget::One(to) => Some(to),
            // An object that is not known may be any; an unresolved run is a gap of its own.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        };
        let keys = match (ce.resolution, one) {
            (Resolution::Builtin, _) => ce
                .external_type_ref
                .as_ref()
                .map_or_else(Vec::new, |t| named(key(&t.kind, &t.name))),
            (Resolution::Resolved, Some(to)) => {
                let rows = object_of.get(to.as_str()).and_then(|o| by_id.get(o));
                (rows.into_iter().flatten().copied())
                    .flat_map(|o| match o.object_type.fold_identifier().as_str() {
                        "pageextension" | "reportextension" => {
                            let mut keys = named(key(
                                o.object_type.trim_end_matches("Extension"),
                                o.extends_target_name.as_deref().unwrap_or_default(),
                            ));
                            keys.extend(keys_of(o));
                            keys
                        }
                        _ => keys_of(o),
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        if keys.iter().any(|k| runs.contains(k)) && seen.insert((&ce.from, &ce.callsite_id)) {
            out.push(ce);
        }
    }
    out
}

/// ENG-593: a [`SOURCE_LOST`] uncertainty on every routine when the lost code
/// may run from anywhere; otherwise on each routine of a file with parse errors
/// or of an extension of its pages and reports, and on each record operation that
/// may run a lost trigger of its tables. A run of an object that has no trigger
/// left, and no extension with one, is an unresolved call already.
fn source_lost_gaps(
    workspace: &ModelEntities,
    lost: &crate::program::model::events::LostCode,
    uncertainty_edges: &mut Vec<UncertaintyEdge>,
) {
    use crate::program::model::events::{OpTable, UnreadableGap};
    use al_syntax::IdentifierFoldExt;
    if lost.files.is_empty() {
        return;
    }
    let anywhere = lost.anywhere();
    let mut seen: HashSet<&str> = HashSet::new();
    for r in &workspace.routines {
        if (anywhere || lost.objects.contains(&r.object_id)) && seen.insert(&r.id) {
            uncertainty_edges.push(UncertaintyEdge {
                from: r.id.clone(),
                uncertainty: Uncertainty {
                    kind: SOURCE_LOST.to_string(),
                    callsite_id: None,
                    operation_id: None,
                    routine_id: None,
                    interface_name: None,
                },
            });
        }
    }
    if anywhere || lost.tables_lc.is_empty() {
        return;
    }
    let tables: HashMap<&str, OpTable<'_>> = workspace
        .tables
        .iter()
        .filter(|t| lost.tables_lc.contains(&t.name.fold_identifier()))
        .map(|t| {
            let of = OpTable {
                name: &t.name,
                number: t.table_number,
            };
            (t.id.as_str(), of)
        })
        .collect();
    // Any operation that raises a table event can run a table trigger.
    let any = UnreadableGap {
        object_type_lc: None,
        publisher_id: None,
        publisher_name_lc: None,
        event_lc: None,
        element_lc: None,
    };
    let mut seen_ops: HashSet<(&str, &str)> = HashSet::new();
    for r in &workspace.routines {
        for op in &r.record_operations {
            let table = op.table_id.as_deref().and_then(|t| tables.get(t)).copied();
            if table.is_some()
                && any.may_match_table_op(&op.op, table, None)
                && seen_ops.insert((&r.id, &op.id))
            {
                uncertainty_edges.push(UncertaintyEdge {
                    from: r.id.clone(),
                    uncertainty: simple_uncertainty_op(SOURCE_LOST, &op.id),
                });
            }
        }
    }
}

/// Engine limits B2: an uncertainty on each publisher routine, and each record
/// operation (its table events), an `unreadable` subscription may be for
/// (`events::unreadable_gap`: narrowed by the parts the engine could read).
/// One edge per (routine, subscriber or operation).
fn unreadable_subscriber_gaps(
    workspace: &ModelEntities,
    event_graph: &EventGraph,
    uncertainty_edges: &mut Vec<UncertaintyEdge>,
) {
    use crate::program::model::events::unreadable_gap;
    let gaps: Vec<(_, &str)> = event_graph
        .edges
        .iter()
        .filter_map(|e| Some((unreadable_gap(e)?, e.subscriber_routine_id.as_str())))
        .collect();
    if gaps.is_empty() {
        return;
    }
    let objects: HashMap<&str, _> = workspace
        .objects
        .iter()
        .map(|o| (o.id.as_str(), o))
        .collect();
    // ENG-1318: an extension's row may have the number, so the id, of a table.
    let tables = crate::program::model::workspace::table_by_id_preferring_real(&workspace.tables);
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    for sym in &event_graph.events {
        let (Some(publisher), Some(object)) = (
            &sym.publisher_routine_id,
            objects.get(sym.publisher_object_id.as_str()),
        ) else {
            continue;
        };
        for (gap, subscriber) in &gaps {
            if gap.may_match(
                &object.object_type,
                &object.name,
                object.object_number,
                &sym.event_name,
            ) && seen.insert((publisher.clone(), (*subscriber).to_string()))
            {
                uncertainty_edges.push(UncertaintyEdge {
                    from: publisher.clone(),
                    uncertainty: Uncertainty {
                        kind: UNREADABLE_SUBSCRIBER.to_string(),
                        callsite_id: None,
                        operation_id: None,
                        routine_id: Some((*subscriber).to_string()),
                        interface_name: None,
                    },
                });
            }
        }
    }
    for r in &workspace.routines {
        for op in &r.record_operations {
            // Model table ids are `{guid}/table/{n}`, not object ids.
            let table = op.table_id.as_deref().and_then(|t| tables.get(t)).map(|t| {
                crate::program::model::events::OpTable {
                    name: &t.name,
                    number: t.table_number,
                }
            });
            let field = op
                .field_arguments
                .as_ref()
                .and_then(|a| a.first())
                .map(String::as_str);
            if gaps
                .iter()
                .any(|(gap, _)| gap.may_match_table_op(&op.op, table, field))
                && seen.insert((r.id.clone(), op.id.clone()))
            {
                uncertainty_edges.push(UncertaintyEdge {
                    from: r.id.clone(),
                    uncertainty: simple_uncertainty_op(UNREADABLE_SUBSCRIBER, &op.id),
                });
            }
        }
    }
}

fn simple_uncertainty_op(kind: &str, operation_id: &str) -> Uncertainty {
    Uncertainty {
        kind: kind.to_string(),
        callsite_id: None,
        operation_id: Some(operation_id.to_string()),
        routine_id: None,
        interface_name: None,
    }
}

// ---------------------------------------------------------------------------
// build_typed_edges — the Phase 0b-β typed `GraphEdge[]`. Faithful port of
// al-sem's `buildTypedEdges`. SourceAnchors are NOT carried (dropped at R3a-1).
// ---------------------------------------------------------------------------

/// The object kind (`"Page"`, …) of a keyword run in member form
/// (`Page.RunModal(..)`, `Codeunit.Run(..)`), or `None` for any other member call.
fn keyword_run_kind(receiver: &str, method: &str) -> Option<String> {
    let kind = match al_syntax::fold_identifier(receiver).as_str() {
        "page" => "Page",
        "codeunit" => "Codeunit",
        "report" => "Report",
        "xmlport" => "XmlPort",
        _ => return None,
    };
    matches!(
        al_syntax::fold_identifier(method).as_str(),
        "run" | "runmodal"
    )
    .then(|| kind.to_string())
}

/// Build a ValueSource for an object-run callsite's target id (al-sem
/// `objectRunTargetIdSource`).
fn object_run_target_id_source(callee: &PCallee) -> ValueSource {
    match callee {
        PCallee::ObjectRun {
            object_kind,
            target_ref,
            target_is_name,
            ..
        } => match target_ref {
            None => ValueSource::Expression,
            Some(target_ref) => {
                if *target_is_name {
                    ValueSource::Enum {
                        enum_name: object_kind.clone(),
                        member: Some(target_ref.clone()),
                    }
                } else {
                    ValueSource::Literal {
                        value: target_ref.clone(),
                    }
                }
            }
        },
        _ => ValueSource::Unknown,
    }
}

/// Derive the target ObjectId for an object-run callee when the targetRef is
/// statically known but the routine entry wasn't resolved (al-sem
/// `objectRunTargetObject`). Returns None when fully dynamic.
///
/// The lookups are the [`SymbolTable`]'s (last wins; an object without a number
/// is never found by number, #83).
///
/// [`SymbolTable`]: crate::program::model::symbol_table::SymbolTable
fn object_run_target_object(
    callee: &PCallee,
    objects: &crate::program::model::symbol_table::SymbolTable<'_>,
) -> Option<String> {
    let PCallee::ObjectRun {
        target_type,
        target_ref,
        target_is_name,
        ..
    } = callee
    else {
        return None;
    };
    let target_ref = target_ref.as_ref()?;
    let object = if *target_is_name {
        objects.object_by_type_name(target_type, target_ref)
    } else {
        objects.object_by_type_number(target_type, target_ref.parse().ok()?)
    };
    object.map(|o| o.id.clone())
}

fn build_typed_edges(
    workspace: &ModelEntities,
    call_edges: &[CallEdge],
    event_graph: &EventGraph,
    rows: &crate::program::model::projection::RowsOfId<'_>,
    configured: &crate::program::model::calls::ConfiguredSites,
) -> Vec<TypedEdge> {
    // ENG-762: whether a caller's call site / record operation is in a configured arm.
    use crate::program::impact_graph::configured_dispatch::SiteKey;
    let at_call = |from: &str, cs: &str| configured.contains(from, || SiteKey::Call(cs.into()));
    let at_op = |from: &str, op: &str| configured.contains(from, || SiteKey::Operation(op.into()));
    // One pass over the routines:
    // - callsite id → &PCallSite (for callee details);
    // - routine id → objectId (for resolved object-run target);
    // - routine id → name (an `implicit-trigger` edge's `trigger_kind`).
    let mut call_site_by_id: HashMap<&str, &crate::program::body::features::PCallSite> =
        HashMap::new();
    let mut object_id_by_routine: HashMap<&str, &str> = HashMap::new();
    let mut routine_name_by_id: HashMap<&str, &str> = HashMap::new();
    for routine in &workspace.routines {
        for cs in &routine.call_sites {
            call_site_by_id.insert(cs.id.as_str(), cs);
        }
        object_id_by_routine.insert(routine.id.as_str(), routine.object_id.as_str());
        routine_name_by_id.insert(routine.id.as_str(), routine.name.as_str());
    }
    let objects_by_type =
        crate::program::model::symbol_table::SymbolTable::build(&workspace.objects, &[]);

    // Group interface "maybe" resolved edges by callsiteId (for candidateCount +
    // interfaceName), mirroring al-sem `interfaceEdgesByCallsite`. Preserve order.
    let mut interface_order: Vec<String> = Vec::new();
    let mut interface_edges_by_callsite: HashMap<String, Vec<&CallEdge>> = HashMap::new();
    for ce in call_edges {
        if ce.dispatch_kind != DispatchKind::Interface || ce.resolution != Resolution::Maybe {
            continue;
        }
        match &ce.target {
            CallTarget::One(_) => {}
            // An implementer of which the build chooses the overload has a `Method` edge.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => continue,
        }
        if !interface_edges_by_callsite.contains_key(&ce.callsite_id) {
            interface_order.push(ce.callsite_id.clone());
        }
        let group = interface_edges_by_callsite
            .entry(ce.callsite_id.clone())
            .or_default();
        // R1c (#160 step 11b §4.6): a collided id's site keeps one candidate
        // per distinct implementer, so its rows do not count one implementer
        // twice. A single-row id's site is untouched.
        if !rows.is_collided(&ce.from) || !group.iter().any(|c| c.target == ce.target) {
            group.push(ce);
        }
    }

    let mut interface_typed_emitted: HashSet<String> = HashSet::new();
    let mut typed_edges: Vec<TypedEdge> = Vec::new();

    for ce in call_edges {
        let one = match &ce.target {
            CallTarget::One(to) => Some(to),
            // No typed edge: each one is a call that runs its target.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        };
        // An implicit-trigger edge (#96) is keyed by its RECORD OPERATION
        // (`callsite_id` = `operation_id` = `"{routine}/opN"`), never a
        // `PCallSite` id, so it is built before the callsite lookup below, which
        // would drop it. `callsite_id` stays `None`: the op id is not a call site
        // (the snapshot's callsite-resolution pass reads `callsite_id`).
        if ce.dispatch_kind == DispatchKind::ImplicitTrigger {
            let Some(to) = one else { continue };
            typed_edges.push(TypedEdge {
                kind: "implicit-trigger".to_string(),
                from: ce.from.clone(),
                to: Some(to.clone()),
                callsite_id: None,
                operation_id: Some(ce.operation_id.clone()),
                event_id: None,
                receiver_type: None,
                interface_name: None,
                candidate_count: None,
                target_object: None,
                object_type: None,
                target_id_source: None,
                trigger_kind: routine_name_by_id
                    .get(to.as_str())
                    .map(|n| (*n).to_string()),
                // The adapter decides `fires` once, from the op (#96 D1). An
                // edge without it reads as `Maybe`, the conservative answer.
                fires: Some(ce.fires.unwrap_or(TriggerFires::Maybe)),
                configured: at_op(&ce.from, &ce.operation_id),
            });
            continue;
        }
        // F1: a table-event edge, keyed by its record operation like an
        // implicit trigger, carries the platform event it raises.
        if ce.dispatch_kind == DispatchKind::TableEvent {
            let Some(to) = one else { continue };
            typed_edges.push(TypedEdge {
                kind: "table-event".to_string(),
                from: ce.from.clone(),
                to: Some(to.clone()),
                callsite_id: None,
                operation_id: Some(ce.operation_id.clone()),
                event_id: ce.table_event.as_ref().map(|t| t.event_id.clone()),
                receiver_type: None,
                interface_name: None,
                candidate_count: None,
                target_object: None,
                object_type: None,
                target_id_source: None,
                trigger_kind: None,
                fires: None,
                configured: at_op(&ce.from, &ce.operation_id),
            });
            continue;
        }
        // ENG-691: a builtin's platform-event edge and a test's handler edge, typed apart,
        // always. A platform-event edge carries its raising call's site in `callsite_id` (the
        // digest tree keeps it) and, as its identity (`operation_id`, what the cone's
        // `TypedOutEdge::site` reads for the caller's guards, `param_guard` records a call's
        // guards under its call-site id) the call-site id too. The cone never reads the
        // `callsite_id` of this kind (`capability_cone::callsite_id_for_edge`), so the subscriber
        // is no callee of the call (`guard_frames`' `callees_at`, the first hop). A handler edge
        // has no call site: its synthetic id.
        if matches!(
            ce.dispatch_kind,
            DispatchKind::PlatformEvent | DispatchKind::TestHandler
        ) {
            let Some(to) = one else { continue };
            let platform = ce.dispatch_kind == DispatchKind::PlatformEvent;
            typed_edges.push(TypedEdge {
                kind: ce.dispatch_kind.as_str().to_string(),
                from: ce.from.clone(),
                to: Some(to.clone()),
                callsite_id: platform.then(|| ce.callsite_id.clone()),
                operation_id: Some(if platform {
                    ce.callsite_id.clone()
                } else {
                    ce.operation_id.clone()
                }),
                event_id: ce.table_event.as_ref().map(|t| t.event_id.clone()),
                receiver_type: None,
                interface_name: None,
                candidate_count: None,
                target_object: None,
                object_type: None,
                target_id_source: None,
                trigger_kind: None,
                fires: ce.fires,
                // A platform event raised by a call is keyed by its call site, one raised by a
                // record operation by the operation's id; a handler edge has no site.
                configured: platform
                    && (at_call(&ce.from, &ce.callsite_id) || at_op(&ce.from, &ce.callsite_id)),
            });
            continue;
        }
        let Some(call_site) = call_site_by_id.get(ce.callsite_id.as_str()) else {
            continue; // opaque (dependency-only) callsite — skip
        };

        if let Some(to) = one {
            // Resolved edges. ENG-464: [`typed_cone_carries`] is the one gate; the unknown-code
            // rule reads it to tell which targeted edges no typed edge (and no cone) carries.
            if !typed_cone_carries(ce) {
                // method unresolved / interface non-maybe etc. — skip
            } else if ce.dispatch_kind == DispatchKind::Direct {
                typed_edges.push(TypedEdge {
                    kind: "direct-call".to_string(),
                    from: ce.from.clone(),
                    to: Some(to.clone()),
                    callsite_id: Some(ce.callsite_id.clone()),
                    operation_id: None,
                    event_id: None,
                    receiver_type: None,
                    interface_name: None,
                    candidate_count: None,
                    target_object: None,
                    object_type: None,
                    target_id_source: None,
                    trigger_kind: None,
                    fires: None,
                    configured: at_call(&ce.from, &ce.callsite_id),
                });
            } else if ce.dispatch_kind == DispatchKind::Method
                && ce.resolution == Resolution::Resolved
            {
                typed_edges.push(TypedEdge {
                    kind: "variable-typed-call".to_string(),
                    from: ce.from.clone(),
                    to: Some(to.clone()),
                    callsite_id: Some(ce.callsite_id.clone()),
                    operation_id: None,
                    event_id: None,
                    receiver_type: Some(ce.receiver_type.clone().unwrap_or_default()),
                    interface_name: None,
                    candidate_count: None,
                    target_object: None,
                    object_type: None,
                    target_id_source: None,
                    trigger_kind: None,
                    // B6 round 2: a run (`Rep.SaveAsPdf(…)`) into a trigger the
                    // run may skip (`CallEdge::fires`).
                    fires: ce.fires,
                    configured: at_call(&ce.from, &ce.callsite_id),
                });
            } else if ce.dispatch_kind == DispatchKind::Interface
                && ce.resolution == Resolution::Maybe
            {
                // Interface dispatch: emit one edge per resolved candidate, once per
                // callsite (when first encountered), then skip.
                if interface_typed_emitted.contains(&ce.callsite_id) {
                    continue;
                }
                interface_typed_emitted.insert(ce.callsite_id.clone());
                let empty: Vec<&CallEdge> = Vec::new();
                let candidates = interface_edges_by_callsite
                    .get(&ce.callsite_id)
                    .unwrap_or(&empty);
                let candidate_count = candidates.len();
                let interface_name = candidates
                    .first()
                    .and_then(|c| c.dispatch_meta.as_ref())
                    .map(|dm| dm.interface_name.clone())
                    .unwrap_or_default();
                for candidate in candidates {
                    let cand_to = match &candidate.target {
                        CallTarget::One(to) => to,
                        // Not in the group (above).
                        CallTarget::OneOf { .. } | CallTarget::NotKnown => continue,
                    };
                    if !call_site_by_id.contains_key(candidate.callsite_id.as_str()) {
                        continue;
                    }
                    typed_edges.push(TypedEdge {
                        kind: "interface-dispatch".to_string(),
                        from: candidate.from.clone(),
                        to: Some(cand_to.clone()),
                        callsite_id: Some(candidate.callsite_id.clone()),
                        operation_id: None,
                        event_id: None,
                        receiver_type: None,
                        interface_name: Some(interface_name.clone()),
                        candidate_count: Some(candidate_count),
                        target_object: None,
                        object_type: None,
                        target_id_source: None,
                        trigger_kind: None,
                        fires: None,
                        configured: at_call(&candidate.from, &candidate.callsite_id),
                    });
                }
            } else if is_object_run_kind(ce.dispatch_kind.as_str()) {
                let Some(object_type) = dispatch_kind_to_object_type(ce.dispatch_kind.as_str())
                else {
                    continue;
                };
                let Some(target_object) = object_id_by_routine.get(to.as_str()) else {
                    continue; // should not happen in a sound model
                };
                typed_edges.push(TypedEdge {
                    kind: "object-run-resolved".to_string(),
                    from: ce.from.clone(),
                    to: Some(to.clone()),
                    callsite_id: Some(ce.callsite_id.clone()),
                    operation_id: None,
                    event_id: None,
                    receiver_type: None,
                    interface_name: None,
                    candidate_count: None,
                    target_object: Some((*target_object).to_string()),
                    object_type: Some(object_type.to_string()),
                    target_id_source: None,
                    trigger_kind: None,
                    // B6 round 2: a trigger the run may skip (`CallEdge::fires`).
                    fires: ce.fires,
                    configured: at_call(&ce.from, &ce.callsite_id),
                });
            } else {
                debug_assert!(false, "typed_cone_carries has no arm for {ce:?}");
            }
        } else {
            // Unresolved edges. A run of a source object that declares no
            // trigger the run reaches is `Builtin` (`program_calls`): it runs no
            // AL code, so it is no unresolved run.
            if is_object_run_kind(ce.dispatch_kind.as_str()) && ce.resolution != Resolution::Builtin
            {
                let Some(object_type) = dispatch_kind_to_object_type(ce.dispatch_kind.as_str())
                else {
                    continue;
                };
                let target_id_source = object_run_target_id_source(&call_site.callee);
                let target_object = object_run_target_object(&call_site.callee, &objects_by_type);
                typed_edges.push(TypedEdge {
                    kind: "object-run-unresolved".to_string(),
                    from: ce.from.clone(),
                    to: None,
                    callsite_id: Some(ce.callsite_id.clone()),
                    operation_id: None,
                    event_id: None,
                    receiver_type: None,
                    interface_name: None,
                    candidate_count: None,
                    target_object,
                    object_type: Some(object_type.to_string()),
                    target_id_source: Some(target_id_source),
                    trigger_kind: None,
                    fires: None,
                    configured: at_call(&ce.from, &ce.callsite_id),
                });
            } else if ce.dispatch_kind == DispatchKind::Dynamic {
                // Dynamic dispatch — objectType from the callee when it's object-run:
                // `Codeunit.Run(<dynamic>)`, or the keyword member form
                // `Page.RunModal(<dynamic>)` (it was skipped, so its cone counted
                // as complete).
                let object_kind = match &call_site.callee {
                    PCallee::ObjectRun { object_kind, .. } => Some(object_kind.clone()),
                    PCallee::Member { receiver, method } => keyword_run_kind(receiver, method),
                    _ => None,
                };
                if let Some(object_kind) = object_kind {
                    let target_id_source = object_run_target_id_source(&call_site.callee);
                    typed_edges.push(TypedEdge {
                        kind: "object-run-unresolved".to_string(),
                        from: ce.from.clone(),
                        to: None,
                        callsite_id: Some(ce.callsite_id.clone()),
                        operation_id: None,
                        event_id: None,
                        receiver_type: None,
                        interface_name: None,
                        candidate_count: None,
                        target_object: None,
                        object_type: Some(object_kind),
                        target_id_source: Some(target_id_source),
                        trigger_kind: None,
                        fires: None,
                        configured: at_call(&ce.from, &ce.callsite_id),
                    });
                }
                // dynamic member call (method dispatch) — not object-run; skip
            }
            // interface / unresolved bare call — skip
        }
    }

    // --- event-dispatch typed edges: bipartite publisher → subscriber ---
    let mut subs_by_event: HashMap<String, Vec<&crate::program::model::events::EventEdge>> =
        HashMap::new();
    for ee in &event_graph.edges {
        subs_by_event
            .entry(ee.event_id.clone())
            .or_default()
            .push(ee);
    }
    let routine_ids: HashSet<&str> = workspace.routines.iter().map(|r| r.id.as_str()).collect();
    for sym in &event_graph.events {
        let Some(publisher_routine_id) = &sym.publisher_routine_id else {
            continue;
        };
        if !routine_ids.contains(publisher_routine_id.as_str()) {
            continue;
        }
        if let Some(list) = subs_by_event.get(&sym.id) {
            for ee in list {
                if !routine_ids.contains(ee.subscriber_routine_id.as_str()) {
                    continue;
                }
                typed_edges.push(TypedEdge {
                    kind: "event-dispatch".to_string(),
                    from: publisher_routine_id.clone(),
                    to: Some(ee.subscriber_routine_id.clone()),
                    callsite_id: None,
                    operation_id: None,
                    event_id: Some(sym.id.clone()),
                    receiver_type: None,
                    interface_name: None,
                    candidate_count: None,
                    target_object: None,
                    object_type: None,
                    target_id_source: None,
                    trigger_kind: None,
                    fires: None,
                    configured: false,
                });
            }
        }
    }

    typed_edges
}

// ===========================================================================
// R3a-1 STABLE PROJECTION — mirrors scripts/r3a1-projection.ts `projectR3a1`.
// ===========================================================================

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PCombinedEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    #[serde(rename = "callsiteId", skip_serializing_if = "Option::is_none")]
    pub callsite_id: Option<String>,
    #[serde(rename = "operationId", skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(rename = "eventId", skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(rename = "subscriberAppId", skip_serializing_if = "Option::is_none")]
    pub subscriber_app_id: Option<String>,
    pub resolution: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PUncertainty {
    pub kind: String,
    #[serde(rename = "callsiteId", skip_serializing_if = "Option::is_none")]
    pub callsite_id: Option<String>,
    #[serde(rename = "operationId", skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(rename = "routineId", skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<String>,
    #[serde(rename = "interfaceName", skip_serializing_if = "Option::is_none")]
    pub interface_name: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PUncertaintyEdge {
    pub from: String,
    pub uncertainty: PUncertainty,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum PValueSource {
    #[serde(rename = "literal")]
    Literal { value: String },
    #[serde(rename = "enum")]
    Enum {
        #[serde(rename = "enumName")]
        enum_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        member: Option<String>,
    },
    #[serde(rename = "table-field")]
    TableField {
        #[serde(rename = "tableId")]
        table_id: String,
        #[serde(rename = "fieldName")]
        field_name: String,
    },
    #[serde(rename = "expression")]
    Expression,
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PTypedEdge {
    pub kind: String,
    pub from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(rename = "callsiteId", skip_serializing_if = "Option::is_none")]
    pub callsite_id: Option<String>,
    #[serde(rename = "operationId", skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(rename = "eventId", skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(rename = "receiverType", skip_serializing_if = "Option::is_none")]
    pub receiver_type: Option<String>,
    #[serde(rename = "interfaceName", skip_serializing_if = "Option::is_none")]
    pub interface_name: Option<String>,
    #[serde(rename = "candidateCount", skip_serializing_if = "Option::is_none")]
    pub candidate_count: Option<usize>,
    #[serde(rename = "targetObject", skip_serializing_if = "Option::is_none")]
    pub target_object: Option<String>,
    #[serde(rename = "objectType", skip_serializing_if = "Option::is_none")]
    pub object_type: Option<String>,
    #[serde(rename = "targetIdSource", skip_serializing_if = "Option::is_none")]
    pub target_id_source: Option<PValueSource>,
    #[serde(rename = "triggerKind", skip_serializing_if = "Option::is_none")]
    pub trigger_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fires: Option<TriggerFires>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PScc {
    pub members: Vec<String>,
    pub recursive: bool,
}

/// The full R3a-1 projection — the vector / golden document shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct R3a1Projection {
    #[serde(rename = "combinedEdges")]
    pub combined_edges: Vec<PCombinedEdge>,
    #[serde(rename = "uncertaintyEdges")]
    pub uncertainty_edges: Vec<PUncertaintyEdge>,
    #[serde(rename = "typedEdges")]
    pub typed_edges: Vec<PTypedEdge>,
    pub sccs: Vec<PScc>,
}

/// Byte-order string compare (al-sem `cmpStable`).
fn cmp_stable(a: &str, b: &str) -> std::cmp::Ordering {
    a.cmp(b)
}

/// Internal RoutineId → StableRoutineId; pass through if unmapped (so a divergence
/// is VISIBLE rather than silently dropped).
fn stable_routine_id(internal: &str, map: &HashMap<String, String>) -> String {
    map.get(internal)
        .cloned()
        .unwrap_or_else(|| internal.to_string())
}

/// Rewrite `${routineId}/<suffix>` (callsiteId `/csN`, operationId `/opN`) → stable
/// form. Internal RoutineId is exactly two `/`-parts, so the suffix is everything
/// after the SECOND `/` (== after the LAST `/`). Mirrors `stableSubId`.
fn stable_sub_id(internal_sub_id: &str, map: &HashMap<String, String>) -> String {
    match internal_sub_id.rsplit_once('/') {
        Some((prefix, suffix)) => match map.get(prefix) {
            Some(stable) => format!("{stable}/{suffix}"),
            None => internal_sub_id.to_string(),
        },
        None => internal_sub_id.to_string(),
    }
}

/// Project an internal EventId to StableEventId via the EventSymbol (eventName +
/// signatureHash). Mirrors `stableEventId` + `stable_event_id_from_symbol`: DUMB
/// `/`→`:` on the publisherObjectId, never parse the raw eventId.
fn stable_event_id(internal_event_id: &str, event_by_id: &HashMap<String, &EventSymbol>) -> String {
    match event_by_id.get(internal_event_id) {
        Some(evt) => format!(
            "{}::{}::{}",
            to_stable_object_id(&evt.publisher_object_id),
            evt.event_name,
            evt.signature_hash
        ),
        None => internal_event_id.to_string(),
    }
}

/// Internal TableId (`appGuid/table/N`) → StableTableId (`appGuid:Table:N`). Mirrors
/// al-sem `toStableTableId`. `"unknown"` passes through.
fn stable_table_id(internal: &str) -> String {
    if internal == "unknown" {
        return "unknown".to_string();
    }
    let parts: Vec<&str> = internal.split('/').collect();
    if parts.len() == 3 && parts[1] == "table" {
        format!("{}:Table:{}", parts[0], parts[2])
    } else {
        internal.to_string()
    }
}

fn project_value_source(vs: &ValueSource) -> PValueSource {
    match vs {
        ValueSource::Literal { value } => PValueSource::Literal {
            value: value.clone(),
        },
        ValueSource::Enum { enum_name, member } => PValueSource::Enum {
            enum_name: enum_name.clone(),
            member: member.clone(),
        },
        ValueSource::TableField {
            table_id,
            field_name,
        } => PValueSource::TableField {
            table_id: stable_table_id(table_id),
            field_name: field_name.clone(),
        },
        ValueSource::Expression => PValueSource::Expression,
        ValueSource::Unknown => PValueSource::Unknown,
    }
}

fn project_combined_edge(
    e: &CombinedEdge,
    map: &HashMap<String, String>,
    event_by_id: &HashMap<String, &EventSymbol>,
) -> PCombinedEdge {
    PCombinedEdge {
        from: stable_routine_id(&e.from, map),
        to: stable_routine_id(&e.to, map),
        kind: e.kind.clone(),
        callsite_id: e.callsite_id.as_ref().map(|c| stable_sub_id(c, map)),
        operation_id: e.operation_id.as_ref().map(|o| stable_sub_id(o, map)),
        event_id: e
            .event_id
            .as_ref()
            .map(|ev| stable_event_id(ev, event_by_id)),
        subscriber_app_id: e.subscriber_app_id.clone(),
        resolution: e.resolution.clone(),
    }
}

fn project_uncertainty(u: &Uncertainty, map: &HashMap<String, String>) -> PUncertainty {
    PUncertainty {
        kind: u.kind.clone(),
        callsite_id: u.callsite_id.as_ref().map(|c| stable_sub_id(c, map)),
        operation_id: u.operation_id.as_ref().map(|o| stable_sub_id(o, map)),
        routine_id: u.routine_id.as_ref().map(|r| stable_routine_id(r, map)),
        interface_name: u.interface_name.clone(),
    }
}

fn project_typed_edge(
    e: &TypedEdge,
    map: &HashMap<String, String>,
    event_by_id: &HashMap<String, &EventSymbol>,
) -> PTypedEdge {
    PTypedEdge {
        kind: e.kind.clone(),
        from: stable_routine_id(&e.from, map),
        to: e.to.as_ref().map(|t| stable_routine_id(t, map)),
        callsite_id: e.callsite_id.as_ref().map(|c| stable_sub_id(c, map)),
        operation_id: e.operation_id.as_ref().map(|o| stable_sub_id(o, map)),
        event_id: e
            .event_id
            .as_ref()
            .map(|ev| stable_event_id(ev, event_by_id)),
        receiver_type: e.receiver_type.clone(),
        interface_name: e.interface_name.clone(),
        candidate_count: e.candidate_count,
        target_object: e.target_object.as_ref().map(|o| to_stable_object_id(o)),
        object_type: e.object_type.clone(),
        target_id_source: e.target_id_source.as_ref().map(project_value_source),
        trigger_kind: e.trigger_kind.clone(),
        fires: e.fires,
    }
}

fn project_scc(scc: &Scc, map: &HashMap<String, String>) -> PScc {
    let mut members: Vec<String> = scc
        .members
        .iter()
        .map(|m| stable_routine_id(m, map))
        .collect();
    members.sort_by(|a, b| cmp_stable(a, b));
    PScc {
        members,
        recursive: scc.recursive,
    }
}

/// Project the combined graph + SCC result to the R3a-1 comparison surface. The
/// `routines` provide the internal→stable id map + event symbols.
pub fn project_r3a1(
    routines: &[ModelRoutine],
    event_graph: &EventGraph,
    graph: &CombinedGraph,
    scc: &SccResult,
) -> R3a1Projection {
    let map: HashMap<String, String> = routines
        .iter()
        .map(|r| (r.id.clone(), r.stable_routine_id.clone()))
        .collect();
    let event_by_id: HashMap<String, &EventSymbol> = event_graph
        .events
        .iter()
        .map(|e| (e.id.clone(), e))
        .collect();

    // Combined edges: al-sem's emission order — sorted nodes → per-from sorted edges.
    let mut combined_edges: Vec<PCombinedEdge> = Vec::new();
    for node in &graph.nodes {
        if let Some(list) = graph.edges_by_from.get(node) {
            for e in list {
                combined_edges.push(project_combined_edge(e, &map, &event_by_id));
            }
        }
    }

    let uncertainty_edges: Vec<PUncertaintyEdge> = graph
        .uncertainty_edges
        .iter()
        .map(|ue| PUncertaintyEdge {
            from: stable_routine_id(&ue.from, &map),
            uncertainty: project_uncertainty(&ue.uncertainty, &map),
        })
        .collect();

    let typed_edges: Vec<PTypedEdge> = graph
        .typed_edges
        .iter()
        .map(|e| project_typed_edge(e, &map, &event_by_id))
        .collect();

    let sccs: Vec<PScc> = scc.sccs.iter().map(|s| project_scc(s, &map)).collect();

    R3a1Projection {
        combined_edges,
        uncertainty_edges,
        typed_edges,
        sccs,
    }
}

// ---------------------------------------------------------------------------
// Model entry point — assemble combined graph + SCC + project (read-once).
// ---------------------------------------------------------------------------

impl Model {
    /// Build the combined graph + Tarjan SCC over the resolved SOURCE-ONLY workspace
    /// and project to the R3a-1 stable shape. Mirrors al-sem's
    /// `indexWorkspace → resolveModel → buildCombinedGraph → tarjanScc → projectR3a1`
    /// (READ-once, no dep hooks, no `computeSummaries`).
    pub fn project_r3a1_combined_graph(&self) -> R3a1Projection {
        let ws = &self.workspace;
        let graph = build_combined_graph(ws, &self.calls, &self.events.graph);

        // Tarjan over the combined graph's adjacency (internal ids, pre-sorted).
        let scc = crate::engine::l4::analysis::graph_scc(&graph);

        project_r3a1(&ws.routines, &self.events.graph, &graph, &scc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::model::symbol_table::tests::numberless;

    /// #96 D1: `fires` per record operation. Validate/Rename always fire; a
    /// literal-`true` RunTrigger fires always; a non-literal one maybe; the bulk
    /// ops are always `Maybe` (the row set may be empty), even with `true`.
    #[test]
    fn trigger_fires_per_operation() {
        use TriggerFires::{Always, Maybe};
        let got: Vec<(&str, Option<bool>, TriggerFires)> = [
            ("Validate", None),
            ("Rename", None),
            ("Insert", Some(true)),
            ("Modify", Some(true)),
            ("Delete", Some(true)),
            ("Insert", None),
            ("Modify", None),
            ("Delete", None),
            ("ModifyAll", Some(true)),
            ("DeleteAll", Some(true)),
            ("ModifyAll", None),
        ]
        .into_iter()
        .map(|(op, rt)| (op, rt, trigger_fires(op, rt)))
        .collect();
        assert_eq!(
            got,
            [
                ("Validate", None, Always),
                ("Rename", None, Always),
                ("Insert", Some(true), Always),
                ("Modify", Some(true), Always),
                ("Delete", Some(true), Always),
                ("Insert", None, Maybe),
                ("Modify", None, Maybe),
                ("Delete", None, Maybe),
                ("ModifyAll", Some(true), Maybe),
                ("DeleteAll", Some(true), Maybe),
                ("ModifyAll", None, Maybe),
            ]
        );
    }

    /// #83: `Codeunit.Run(0)`-shaped lookups by number 0 must not pick one of the
    /// numberless objects of that kind (it used to return whichever came last).
    #[test]
    fn numberless_objects_are_not_an_object_run_target_by_number_zero() {
        let objects = [numberless("ifoo"), numberless("ibar")];
        let table = crate::program::model::symbol_table::SymbolTable::build(&objects, &[]);
        let run = |target_ref: &str, target_is_name: bool| PCallee::ObjectRun {
            object_kind: "interface".into(),
            target_type: "Interface".into(),
            target_ref: Some(target_ref.into()),
            target_is_name,
        };
        assert_eq!(object_run_target_object(&run("0", false), &table), None);
        assert_eq!(
            object_run_target_object(&run("ifoo", true), &table).as_deref(),
            Some("app/Interface/@ifoo")
        );
    }
}
