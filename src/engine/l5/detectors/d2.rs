//! D2 — an event raised INSIDE a loop whose subscribers touch the database. Port
//! of al-sem `src/detectors/d2-event-fanout-in-loop.ts`. The complement of d1: d1
//! SKIPS event-dispatch edges; d2 is the detector that HANDLES them.
//!
//! Detection (NOT a single walk from the loop): for each primary routine, for each
//! in-loop callsite that resolves to an event-PUBLISHER routine, enumerate the
//! publisher's event-dispatch SUBSCRIBER edges. Each subscriber whose summary
//! `touchesDb != "no"` is a witness; a supplementary `walk_evidence` from the
//! subscriber locates the exact DB op site (the same PW-0 substrate d1 uses, with a
//! D1-shaped policy: terminals = the routine's db-touching record ops, expand over
//! non-event-dispatch db-reaching edges).
//!
//! Two keys (mirrors d1):
//!   - `id` = `d2/{loopId}/{eventId}` — drops within-walker duplicates (same loop
//!     publishes same event from two callsites).
//!   - `rootCauseKey` = `d2/{eventId}` — `merge_by_terminal` folds M different loops
//!     publishing the SAME event into ONE finding with the others in
//!     `additionalPaths`.
//!
//! Two-stage collapse: dedup by `id` (first-wins) → `merge_by_terminal`. Fingerprint
//! computed AFTER merge (affectedObjects/affectedTables are unioned across paths),
//! then sort by `id`.
//!
//! d2 does NOT set `eventKind` / `crossExtensionSubscribers` (al-sem leaves them
//! unset) — they stay `None`.
//!
//! ## Source-only role path
//! `roleOf(routine) === "primary"` holds for every routine in the SOURCE-ONLY Rust
//! pipeline, so the role gate is a no-op pass (mirrors d1).

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::engine::l4::combined_graph::CombinedEdge;
use crate::engine::l4::cone_derived::{ConeDerivedStore, TOUCHES_PHYSICAL_TABLE};
use crate::engine::l4::summary::{Uncertainty, dedupe_uncertainties};
use crate::engine::l5::capability_query::{EffectPresence, touches_physical_table_derived};
use crate::engine::l5::confidence::{UncertaintyLite, coverage_lites, to_confidence, with_walked};
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{
    anchor_of, is_known_temp, is_terminator_next, op_targets_virtual_system_table,
};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, SourceAnchor, id_list,
};
use crate::engine::l5::op_classification::{classify_op, is_db_touching_class};
use crate::engine::l5::path_merge::merge_by_terminal;
use crate::engine::l5::path_walker::{
    PathCtx, Terminal, WalkBounds, WalkOpts, WalkPolicy, WalkStop, walk_evidence,
};
use crate::engine::l5::registry::{CONFIGURED_ONLY, DetectorError, DetectorOutput, DetectorStats};
use crate::engine::l5::table_display::{DescribeOp, describe_table};
use crate::program::model::calls::ConfiguredSites;
use crate::program::model::workspace::{Model, ModelRoutine, ModelTable};

pub(crate) const DETECTOR: &str = "d2-event-fanout-in-loop";

const BOUNDS: WalkBounds = WalkBounds {
    max_depth: 20,
    max_nodes: 500,
};

/// `${op} on ${describeTable(op, routine, tableById)}` — the terminal step note.
fn table_note(
    op: &crate::program::model::workspace::ModelRecordOperation,
    routine: Option<&ModelRoutine>,
    table_by_id: &HashMap<&str, &ModelTable>,
) -> String {
    let describe = DescribeOp {
        table_id: op.table_id.as_deref(),
        record_variable_name: &op.record_variable_name,
    };
    format!(
        "{} on {}",
        op.op,
        describe_table(&describe, routine, table_by_id)
    )
}

/// The D2 WalkPolicy — identical in shape to D1's (terminals = db-touching record
/// ops; expand over non-event-dispatch db-reaching edges). It is the SUPPLEMENTARY
/// walk that locates the exact DB op inside a witness subscriber.
#[derive(Clone, Copy)]
struct D2Policy<'a> {
    routine_by_id: &'a HashMap<&'a str, &'a ModelRoutine>,
    /// Engine limits B2: the row (`#if` arm) that holds a site.
    arms: &'a crate::program::model::projection::ArmRows<'a>,
    table_by_id: &'a HashMap<&'a str, &'a ModelTable>,
    summaries: &'a HashMap<String, crate::engine::l5::full_summary::FullRoutineSummary>,
    edges_by_from: &'a HashMap<String, Vec<CombinedEdge>>,
    call_site_by_id: &'a HashMap<&'a str, &'a crate::program::body::features::PCallSite>,
    /// ⟨C1 Task 2⟩ The derived cone substrate `expand`'s `touchesDb` gate reads.
    cone_derived: &'a ConeDerivedStore,
    /// ENG-762: also follow what only a configured dispatch runs: an arm's own calls and
    /// operations, and a routine that touches a table only through one (the walk that counts
    /// `CONFIGURED_ONLY` and tells what the node budget hid before; it reports nothing).
    with_arms: bool,
    /// Set when a walk met one of those: only then do the two walks differ.
    met_arm: &'a std::cell::Cell<bool>,
    configured: &'a ConfiguredSites,
}

impl D2Policy<'_> {
    /// The walk met something only a configured dispatch runs: whether this walk follows it.
    fn through_arm(&self) -> bool {
        self.met_arm.set(true);
        self.with_arms
    }
}

/// ENG-762: `routine_id` touches a physical table only through a configured dispatch.
fn arm_touches_physical_table(store: &ConeDerivedStore, routine_id: &str) -> bool {
    let arms = store.code_and_arms().arms;
    arms.conditional_flags_of(routine_id) & TOUCHES_PHYSICAL_TABLE != 0
}

impl<'a> WalkPolicy for D2Policy<'a> {
    fn terminals_at(&self, node: &str, _ctx: &PathCtx) -> Vec<Terminal> {
        let Some(last) = self.routine_by_id.get(node).copied() else {
            return Vec::new();
        };
        // Engine limits B2: every `#if` arm (row) holds its own ops.
        self.arms
            .rows_or(node, last)
            .into_iter()
            .flat_map(|r| r.record_operations.iter().map(move |op| (r, op)))
            .filter(|(_, op)| is_db_touching_class(classify_op(&op.op)))
            // Class C (G-1): a `until <var>.Next() …` terminator is the subscriber
            // loop's own cursor advancement, never an actionable db op — mirrors
            // d1's interprocedural terminal filter (d1.rs).
            .filter(|(_, op)| !is_terminator_next(op))
            // Class C (G-6): an op on a BC virtual/system table reads the platform's
            // in-memory metadata store (no SQL round-trip), so it is never a d2
            // terminal — mirrors d1.
            .filter(|(r, op)| !op_targets_virtual_system_table(op, r, self.table_by_id))
            // Class A: an op provably on a Known(true) temporary record does no
            // physical-db work — mirrors d33's temp gate.
            .filter(|(r, op)| !is_known_temp(op, r))
            .filter(|(_, op)| {
                !self.configured.at_arm_site(node, [Some(op.id.as_str())]) || self.through_arm()
            })
            .map(|(_, op)| Terminal {
                routine_id: node.to_string(),
                local_loop_depth: op.loop_stack.len() as i64,
                op_id: Some(op.id.clone()),
            })
            .collect()
    }

    fn expand(&self, node: &str, _ctx: &PathCtx) -> Vec<CombinedEdge> {
        let Some(edges) = self.edges_by_from.get(node) else {
            return Vec::new();
        };
        edges
            .iter()
            .filter(|e| {
                if crate::engine::l4::combined_graph::is_subscriber_edge(&e.kind) {
                    return false;
                }
                let Some(s) = self.summaries.get(&e.to) else {
                    return false;
                };
                let by_code =
                    touches_physical_table_derived(self.cone_derived, s) != EffectPresence::No;
                let ids = [e.callsite_id.as_deref(), e.operation_id.as_deref()];
                if by_code && !self.configured.at_arm_site(node, ids) {
                    return true;
                }
                (by_code || arm_touches_physical_table(self.cone_derived, &s.routine_id))
                    && self.through_arm()
            })
            .cloned()
            .collect()
    }

    fn build_hop_step(&self, edge: &CombinedEdge, _ctx: &PathCtx) -> EvidenceStep {
        // Engine limits B2: the caller's row (its `#if` arm) that holds the call.
        let from_routine = self
            .routine_by_id
            .get(edge.from.as_str())
            .copied()
            .map(|r| {
                edge.callsite_id
                    .as_deref()
                    .map_or(r, |cid| self.arms.row_for(&edge.from, cid, r))
            });
        let cs = edge.callsite_id.as_ref().and_then(|cid| {
            from_routine.and_then(|fr| fr.call_sites.iter().find(|c| &c.id == cid))
        });
        let to_name = self
            .routine_by_id
            .get(edge.to.as_str())
            .map(|r| r.name.clone())
            .unwrap_or_else(|| edge.to.clone());
        let trigger_note = if edge.kind == "implicit-trigger" {
            format!(" (via implicit {to_name} trigger)")
        } else {
            String::new()
        };
        let source_anchor = if let Some(cs) = cs {
            anchor_of(&cs.source_anchor, from_routine.unwrap())
        } else if let Some(fr) = from_routine {
            anchor_of(&fr.source_anchor, fr)
        } else {
            SourceAnchor {
                source_unit_id: String::new(),
                start_line: 0,
                start_column: 0,
                end_line: 0,
                end_column: 0,
                enclosing_routine_id: edge.from.clone(),
                syntax_kind: "call".to_string(),
                normalized_text_hash: None,
                leading_context_hash: None,
                trailing_context_hash: None,
            }
        };
        EvidenceStep {
            routine_id: edge.from.clone(),
            operation_id: None,
            callsite_id: edge.callsite_id.clone(),
            loop_id: None,
            source_anchor,
            note: format!("calls {to_name}{trigger_note}"),
        }
    }

    fn build_terminal_step(&self, t: &Terminal, _ctx: &PathCtx) -> EvidenceStep {
        // Engine limits B2: the row (its `#if` arm) that holds the op.
        let routine = self
            .routine_by_id
            .get(t.routine_id.as_str())
            .copied()
            .map(|r| {
                t.op_id
                    .as_deref()
                    .map_or(r, |oid| self.arms.row_for(&t.routine_id, oid, r))
            });
        let op = t.op_id.as_ref().and_then(|oid| {
            routine.and_then(|r| r.record_operations.iter().find(|o| &o.id == oid))
        });
        match op {
            Some(op) => EvidenceStep {
                routine_id: t.routine_id.clone(),
                operation_id: Some(op.id.clone()),
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&op.source_anchor, routine.unwrap()),
                note: table_note(op, routine, self.table_by_id),
            },
            None => EvidenceStep {
                routine_id: t.routine_id.clone(),
                operation_id: t.op_id.clone(),
                callsite_id: None,
                loop_id: None,
                source_anchor: SourceAnchor {
                    source_unit_id: String::new(),
                    start_line: 0,
                    start_column: 0,
                    end_line: 0,
                    end_column: 0,
                    enclosing_routine_id: t.routine_id.clone(),
                    syntax_kind: String::new(),
                    normalized_text_hash: None,
                    leading_context_hash: None,
                    trailing_context_hash: None,
                },
                note: String::new(),
            },
        }
    }

    fn loop_depth_of_edge(&self, edge: &CombinedEdge) -> i64 {
        edge.callsite_id
            .as_ref()
            .and_then(|cid| self.call_site_by_id.get(cid.as_str()))
            .map(|cs| cs.loop_stack.len() as i64)
            .unwrap_or(0)
    }
}

pub fn detect_d2(resolved: &Model, ctx: &DetectorContext) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;

    // model.routines.filter(r.kind === "event-publisher").map(r.id).
    let publisher_routine_ids: HashSet<&str> = ws
        .routines
        .iter()
        .filter(|r| r.declares_event())
        .map(|r| r.id.as_str())
        .collect();

    // resolvePublishedEvent(operationId): resolvedCallEdgeByOperation.get(op).to →
    // eventByPublisher.get(to).id. Build both indexes (first-writer-wins).
    // resolvedCallEdgeByOperation: first resolved combined edge per operationId.
    // Iterate the SORTED node list (not edges_by_from.values(), whose HashMap order is
    // nondeterministic) so first-writer-wins is stable — mirroring al-sem's ordered
    // model.callGraph scan. (For a single-target publish callsite the operationId has one
    // resolved edge, so the pick is unambiguous; the sort only matters defensively.)
    let mut edge_by_operation: HashMap<&str, &CombinedEdge> = HashMap::new();
    for node in &ctx.graph.nodes {
        if let Some(edges) = ctx.graph.edges_by_from.get(node) {
            for e in edges {
                if let Some(op) = &e.operation_id {
                    edge_by_operation.entry(op.as_str()).or_insert(e);
                }
            }
        }
    }
    // eventByPublisher: first EventSymbol per publisherRoutineId → its event id.
    let mut event_by_publisher: HashMap<&str, &str> = HashMap::new();
    for sym in &ctx.event_graph.events {
        if let Some(pr) = &sym.publisher_routine_id {
            event_by_publisher
                .entry(pr.as_str())
                .or_insert(sym.id.as_str());
        }
    }
    // eventName lookup: event id → eventName.
    let mut event_name_by_id: HashMap<&str, &str> = HashMap::new();
    for sym in &ctx.event_graph.events {
        event_name_by_id
            .entry(sym.id.as_str())
            .or_insert(sym.event_name.as_str());
    }
    let resolve_published_event = |operation_id: &str| -> Option<String> {
        let edge = edge_by_operation.get(operation_id)?;
        event_by_publisher
            .get(edge.to.as_str())
            .map(|s| s.to_string())
    };

    let met_arm = std::cell::Cell::new(false);
    let policy = D2Policy {
        routine_by_id: &ctx.routine_by_id,
        arms: &ctx.arm_rows,
        table_by_id: &ctx.table_by_id,
        summaries: &ctx.summaries,
        edges_by_from: &ctx.graph.edges_by_from,
        call_site_by_id: &ctx.call_site_by_id,
        cone_derived: &ctx.cone_derived,
        with_arms: false,
        met_arm: &met_arm,
        configured: &resolved.calls.configured,
    };
    let policy_with_arms = D2Policy {
        with_arms: true,
        ..policy
    };
    // ENG-762: whether the walk that also follows arms finds a database operation from `sub`.
    let finds_with_arms = |sub: &str| {
        let opts = WalkOpts {
            initial_loop_depth: 0,
            initial_steps: Vec::new(),
        };
        walk_evidence(
            sub,
            &policy_with_arms,
            BOUNDS,
            opts,
            ctx.uncertainty_view(),
            None,
        )
        .iter()
        .any(|r| r.stop == WalkStop::Complete)
    };

    let mut findings: Vec<Finding> = Vec::new();
    // ENG-762 rule E: per finding id, the first raise of it, an arm's included: master's
    // first-wins shown location, which a kept finding keeps when the cut drops that raise.
    let mut first_raise: HashMap<String, SourceAnchor> = HashMap::new();
    let mut candidates_considered = 0usize;
    // Walks the node budget cut short (TLS-106: an internal incompleteness signal).
    let mut budget_cuts = 0u64;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_opaque_callee = 0u64;
    let mut skipped_dynamic_dispatch = 0u64;
    let mut unresolved_subscriber = 0u64;
    let mut skipped_configured_only = 0u64;

    for routine in &ws.routines {
        // roleOf(routine) === "primary": source-only ⇒ always true.
        if !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        candidates_considered += 1;

        for cs in &routine.call_sites {
            if cs.loop_stack.is_empty() {
                continue; // publish must be inside a loop
            }
            // Resolved edge for this callsite.
            let edge = ctx.graph.edges_by_from.get(&routine.id).and_then(|edges| {
                edges
                    .iter()
                    .find(|e| e.callsite_id.as_deref() == Some(cs.id.as_str()))
            });
            let Some(edge) = edge else {
                skipped_opaque_callee += 1;
                continue; // opaque callee
            };
            if edge.kind == "interface" || edge.kind == "dynamic" {
                skipped_dynamic_dispatch += 1;
                continue;
            }
            if !publisher_routine_ids.contains(edge.to.as_str()) {
                continue; // not an event publish
            }
            let Some(event_id) = resolve_published_event(&cs.operation_id) else {
                continue;
            };

            // Subscriber edges: event-dispatch edges from the publisher for THIS event.
            let mut sub_edges: Vec<&CombinedEdge> = ctx
                .graph
                .edges_by_from
                .get(&edge.to)
                .map(|edges| {
                    edges
                        .iter()
                        .filter(|e| {
                            e.kind == "event-dispatch"
                                && e.event_id.as_deref() == Some(event_id.as_str())
                        })
                        .collect()
                })
                .unwrap_or_default();
            // ENG-494: a subscriber that is itself an event raises it each time it runs (BC 28,
            // tests/bc-probes/eng494-subscriber-event), so its own subscribers run on every
            // iteration too: add their dispatch edges, once per relay (a cycle stops there).
            // `relay_from`: each relay's own raiser, so the evidence can show the hops to a subscriber.
            // A relay reached by a subscription that may be skipped (`dispatch.conditional`: an
            // unbound manual subscription) is not followed: it may never run, so "every iteration"
            // would be false (sol r3 #3 / r4 #1). That keeps master's behaviour for the shape;
            // ENG-503 has the general case (d2 ignores `conditional` for direct subscribers too).
            let mut relays: HashSet<&str> = HashSet::from([edge.to.as_str()]);
            let mut relay_from: HashMap<&str, &str> = HashMap::new();
            let mut i = 0;
            while i < sub_edges.len() {
                let sub = sub_edges[i].to.as_str();
                let from = sub_edges[i].from.as_str();
                let skippable = sub_edges[i]
                    .dispatch
                    .as_ref()
                    .is_some_and(|d| d.conditional);
                i += 1;
                if skippable || !publisher_routine_ids.contains(sub) || !relays.insert(sub) {
                    continue;
                }
                relay_from.insert(sub, from);
                // Nor is a skippable subscription of the relay's own event counted (Fable fix-r4
                // #2): master never saw it. A direct one of the raised event still is (ENG-503).
                if let Some(edges) = ctx.graph.edges_by_from.get(sub) {
                    sub_edges.extend(edges.iter().filter(|e| {
                        e.kind == "event-dispatch"
                            && !e.dispatch.as_ref().is_some_and(|d| d.conditional)
                    }));
                }
            }

            let event_name = event_name_by_id
                .get(event_id.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| event_id.clone());

            let loop_id = cs.loop_stack.last().expect("non-empty loop_stack").clone();
            // ENG-762: only a configured dispatch runs the raise in this loop, so every
            // subscriber's work here happens only through it.
            let arm_raise = routine.loops.iter().any(|l| {
                l.id == loop_id
                    && resolved.calls.configured.only_an_arm_joins(
                        &routine.id,
                        cs.source_anchor.start(),
                        l.source_anchor.start(),
                    )
            });
            let id = format!("d2/{loop_id}/{event_id}");
            if arm_raise {
                first_raise
                    .entry(id.clone())
                    .or_insert_with(|| anchor_of(&cs.source_anchor, routine));
            }
            let loop_step = EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: None,
                callsite_id: Some(cs.id.clone()),
                loop_id: Some(loop_id.clone()),
                source_anchor: anchor_of(&cs.source_anchor, routine),
                note: format!("loop raises event {event_name}"),
            };

            let mut subscriber_steps: Vec<EvidenceStep> = Vec::new();
            let mut affected_objects: BTreeSet<String> = BTreeSet::new();
            affected_objects.insert(routine.object_id.clone());
            let mut affected_tables: BTreeSet<String> = BTreeSet::new();
            // ENG-762: what the counted subscribers may write only through a configured
            // dispatch: not affected tables, but the text says how many are left out.
            let mut arm_tables: BTreeSet<String> = BTreeSet::new();
            // The counted subscribers' solver sets and walks, then (ENG-287)
            // their cones, cap the confidence.
            let mut uncertainties: Vec<Uncertainty> = Vec::new();
            let mut counted: Vec<&str> = Vec::new();
            let mut any_db_subscriber = false;
            let mut arm_only = false;
            let mut found_with_arms = false;
            let mut all_resolved = true;

            for sub_edge in &sub_edges {
                if sub_edge.resolution != "resolved" {
                    all_resolved = false;
                }
                let Some(sub_routine) = ctx.routine_by_id.get(sub_edge.to.as_str()).copied() else {
                    unresolved_subscriber += 1;
                    continue; // unresolvedSubscriber
                };
                if !sub_routine.body_available {
                    all_resolved = false;
                    continue;
                }
                let Some(sub_summary) = ctx.summaries.get(&sub_routine.id) else {
                    continue;
                };
                let by_code = touches_physical_table_derived(&ctx.cone_derived, sub_summary)
                    != EffectPresence::No;
                if !by_code || arm_raise {
                    arm_only = arm_only
                        || ((by_code
                            || arm_touches_physical_table(
                                &ctx.cone_derived,
                                &sub_summary.routine_id,
                            ))
                            && finds_with_arms(&sub_routine.id));
                    continue;
                }

                // Class A/C: the pre-filter above (⟨issue 100⟩ d2's own
                // `TOUCHES_PHYSICAL_TABLE` bit) already drops a subscriber whose
                // complete cone holds only known-temporary NON-read table facts
                // (temp reads keep the bit: a temp host's FlowField reads physical
                // tables). d1 keeps the coarser `touches_db_derived`, because its
                // temporary terminals are deliberate (`d1_graph.rs`). The bit is
                // unaware of the other structural suppression signals
                // (terminator-Next, virtual/system table) that the D2Policy
                // `terminals_at` filters out (mirroring d1). It DOES see a
                // temporary record this subscriber passes to a `var` parameter:
                // cone facts are resolved in the reaching routine's frame (pd_solve
                // specialises it to known-temp; issue #100 mechanism (e)). Run the
                // supplementary walk FIRST and only count
                // this subscriber as a real db subscriber when it yields a Complete
                // path to a SURVIVING (non-suppressed) db op — so a subscriber whose
                // ops are ALL terminator/virtual/temp does not make d2 fire.
                met_arm.set(false);
                let results = walk_evidence(
                    &sub_routine.id,
                    &policy,
                    BOUNDS,
                    WalkOpts {
                        initial_loop_depth: 0,
                        initial_steps: Vec::new(),
                    },
                    ctx.uncertainty_view(),
                    // Hot-tier walk stats are a d1-only concern for now.
                    None,
                );
                budget_cuts += results
                    .iter()
                    .filter(|r| r.stop == WalkStop::NodeBudgetCut)
                    .count() as u64;
                let complete = results.iter().find(|r| r.stop == WalkStop::Complete);
                found_with_arms = found_with_arms
                    || if met_arm.get() {
                        finds_with_arms(&sub_routine.id)
                    } else {
                        complete.is_some()
                    };
                let Some(complete) = complete else {
                    continue;
                };

                any_db_subscriber = true;
                counted.push(sub_routine.id.as_str());
                affected_objects.insert(sub_routine.object_id.clone());
                // The subscriber's own per-node set (core summary ∪ its to-less
                // call-site edges), as before ENG-287.
                uncertainties.extend(ctx.uncertainty_view().values_of(&sub_routine.id).cloned());
                let code = ctx.cone_derived.code_only();
                for t in code.writes_tables_of(&sub_summary.routine_id) {
                    affected_tables.insert(t);
                }
                let arms = ctx.cone_derived.code_and_arms().arms;
                arm_tables.extend(
                    arms.conditional_physical_writes_of(&sub_summary.routine_id)
                        .into_keys(),
                );
                let sub_object_name = ctx
                    .declaring
                    .of(sub_routine)
                    .map(|o| o.name.clone())
                    .unwrap_or_else(|| sub_routine.object_id.clone());
                let sub_app_id = sub_edge.subscriber_app_id.clone().unwrap_or_default();
                // ENG-494: the relays between the raised event and this subscriber, outermost first.
                let mut relay_chain: Vec<&str> = Vec::new();
                let mut at = sub_edge.from.as_str();
                while at != edge.to.as_str() && !relay_chain.contains(&at) {
                    relay_chain.push(at);
                    match relay_from.get(at) {
                        Some(up) => at = up,
                        None => break,
                    }
                }
                for relay in relay_chain.iter().rev() {
                    if let Some(r) = ctx.event_row(relay) {
                        subscriber_steps.push(EvidenceStep {
                            routine_id: r.id.clone(),
                            operation_id: None,
                            callsite_id: None,
                            loop_id: None,
                            source_anchor: anchor_of(&r.source_anchor, r),
                            note: format!("subscriber {} raises its own event {}", r.name, r.name),
                        });
                    }
                }
                subscriber_steps.push(EvidenceStep {
                    routine_id: sub_routine.id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: anchor_of(&sub_routine.source_anchor, sub_routine),
                    note: format!(
                        "subscriber {} in {} (app {}) touches the database",
                        sub_routine.name, sub_object_name, sub_app_id
                    ),
                });

                subscriber_steps.extend(complete.path.iter().cloned());
                uncertainties.extend(complete.uncertainties.iter().cloned());
                if let Some(term) = complete.path.last()
                    && let Some(op_id) = &term.operation_id
                    && let Some(term_routine) = ctx.routine_for_site(&term.routine_id, op_id)
                    && let Some(term_op) = term_routine
                        .record_operations
                        .iter()
                        .find(|o| &o.id == op_id)
                    && let Some(tid) = &term_op.table_id
                {
                    affected_tables.insert(tid.clone());
                }
            }

            if !any_db_subscriber {
                skipped_configured_only += u64::from(arm_only || found_with_arms);
                continue;
            }
            // ENG-762: with the arms the node budget ran out before any operation, so this
            // finding was hidden; leaving the arms out must not bring it in as new.
            if !found_with_arms && !arm_only {
                budget_cuts += 1;
                continue;
            }

            let base_level = if all_resolved { "likely" } else { "possible" };
            let confidence: FindingConfidence = to_confidence(
                &with_walked(
                    dedupe_uncertainties(uncertainties)
                        .iter()
                        .map(UncertaintyLite::of)
                        .collect(),
                    &coverage_lites(ctx, counted),
                ),
                base_level,
            );

            let mut evidence_path = Vec::with_capacity(1 + subscriber_steps.len());
            evidence_path.push(loop_step);
            evidence_path.extend(subscriber_steps);

            let mut root_cause = format!(
                "{} raises {event_name} inside a loop; subscribers touch the database \
                 every iteration.",
                routine.name
            );
            let unlisted = arm_tables.difference(&affected_tables).count();
            if unlisted > 0 {
                root_cause.push_str(&format!(
                    " Through a configured workflow (Workflow Response Handling) the \
                     subscribers may write up to {unlisted} more {}, not listed.",
                    if unlisted == 1 { "table" } else { "tables" }
                ));
            }

            let finding = Finding {
                id: id.clone(),
                root_cause_key: format!("d2/{event_id}"),
                detector: DETECTOR.to_string(),
                title: "Event raised inside a loop fans out to database work".into(),
                root_cause,
                severity: "high".to_string(),
                confidence,
                primary_location: first_raise
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| anchor_of(&cs.source_anchor, routine)),
                evidence_path,
                additional_paths: None,
                affected_objects: id_list(affected_objects),
                affected_tables: id_list(affected_tables),
                fix_options: vec![FixOption {
                    description:
                        "Raise the event once outside the loop, or batch the work the subscribers do."
                            .to_string().into(),
                    safety: "medium".into(),
                }],
                provenance: vec![Evidence {
                    source: "tree-sitter",
                    note: None,
                }],
                actionable_anchor: None,
                fingerprint: None,
                event_kind: None,
                cross_extension_subscribers: None,
                cohort_contexts: None,
                // ENG-154: the event (routine-independent already); the tables are every
                // table its subscribers' cones write, a derived set.
                loose_subject: Some(crate::engine::l5::finding::LooseSubject {
                    object_id: None,
                    key: format!("d2/{event_id}"),
                    own_table: false,
                }),
            };
            // Fingerprint deferred until AFTER merge_by_terminal.
            findings.push(finding);
        }
    }

    // Two-stage collapse: dedup by id (first-wins) → merge_by_terminal.
    let mut seen: HashSet<String> = HashSet::new();
    let mut deduped: Vec<Finding> = Vec::new();
    for f in findings {
        if seen.contains(&f.id) {
            continue;
        }
        seen.insert(f.id.clone());
        deduped.push(f);
    }
    let mut merged = merge_by_terminal(deduped);
    for f in &mut merged {
        f.fingerprint = Some(fp_index.fingerprint_of(f));
    }
    merged.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = merged.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("opaqueCallee", skipped_opaque_callee);
    stats.add_skip("dynamicDispatch", skipped_dynamic_dispatch);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("unresolvedSubscriber", unresolved_subscriber);
    stats.add_skip(CONFIGURED_ONLY, skipped_configured_only);
    stats.add_cut("nodeBudgetCut", budget_cuts);
    Ok(DetectorOutput {
        findings: merged,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}
