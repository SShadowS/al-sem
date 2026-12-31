//! R4-F Stage-3b — DIGEST witness + effects + occurrence-build path.
//!
//! Byte-parity port of al-sem's digest query slice:
//!   - `src/digest/effect-taxonomy.ts`  → effect_type_of / effect_detail_of / resource_display_of
//!   - `src/query/indexes.ts`           → build_fingerprint_indexes
//!   - `src/query/witness.ts`           → reconstruct_witness_paths (direct + inherited BFS)
//!   - `src/query/hop-projection.ts`    → project_path / project_hop (QueryWitnessHop)
//!   - `src/digest/digest-query.ts`     → digest_query (per-root effect build + dedupe + merge)
//!   - `src/digest/ordering-engine.ts`  → the OCCURRENCE-BUILD slice (canonical_key + occurrence_id)
//!
//! The `occurrenceId` (= `factId`) is the parity crux:
//!
//! ```text
//! factId = sha256Hex( routineId + "|" + linkSignature + "|"
//!                    + (evidenceOperationId? "operation":"callsite") + "|"
//!                    + (evidenceOperationId ?? evidenceCallsiteId ?? "") + "|"
//!                    + effectType )[0..16]
//! ```
//!
//! where `linkSignature = viaPaths[0].map(hop ->
//!   "{fromRoutineId}>{toRoutineId??""}@{callsiteId??""}/{kind}/{edgeId??""}/{""}").join(",")`.
//! `QueryWitnessHop` has NO `edgeId` → always "" → each hop segment ends "//".
//!
//! ## Determinism (R4-F Rev2)
//!
//! - effectMap, the index buckets, seenCanonicalKeys = `IndexMap`-style ordered `Vec`s;
//!   NO `HashMap` iteration reaches output / path-choice / hash.
//! - BFS queue = `VecDeque` (FIFO). All sorts stable (`sort_by`, chained `.cmp`).
//! - The JSON-stringify tiebreak serializer (`hops_json` / `value_source_json`)
//!   reproduces V8 `JSON.stringify` byte-for-byte: struct-field declaration order =
//!   the TS object-literal field order per hop variant, `None`/`undefined` OMITTED,
//!   no whitespace, standard escaping. ASCII corpus → ordinal `str::cmp` everywhere.
//! - Conditionality / transactionContext / guarantees / scopedGuarantees are STAGE 4
//!   and EXCLUDED from this projection.

use crate::fxhash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use serde::Serialize;

use crate::engine::ids::sha256_hex;
use crate::engine::l4::combined_graph::TriggerFires;
use crate::engine::l4::effect_lattice::TempStateKind;
use crate::engine::l5::commit_scope::CbGraph;
use crate::engine::l5::snapshot::{
    CapabilitySnapshot, EdgeIx, PdArena, SnapCapabilityExtra, SnapTempState, SnapValueSource,
    SnapshotCallsiteEvidence, SnapshotGraphEdge, StateIx, compose_snapshot,
};
use crate::program::model::workspace::Model;

// ===========================================================================
// effect-taxonomy.ts — effectTypeOf / effectDetailOf / resourceDisplayOf
// ===========================================================================

/// `mapOp` (effect-taxonomy.ts). Returns `None` for execute/subscribe/read.
/// Under digest's `--include-reads` (#246), [`digest_one_root`] maps a table
/// read to `DB_READ` itself; `map_op` stays read-blind for every other reader.
fn map_op(op: &str) -> Option<&'static str> {
    match op {
        "commit" => Some("COMMIT"),
        "insert" => Some("DB_INSERT"),
        // `Rename` changes a row's primary key: a modify of the row (G19: with no
        // entry it was no effect at all, so `writes-table` never saw it). The
        // evidence excerpt keeps the `.Rename`.
        "modify" | "rename" => Some("DB_MODIFY"),
        "delete" => Some("DB_DELETE"),
        "publish" => Some("EVENT_PUBLISH"),
        "send" => Some("HTTP"),
        "store-read" | "store-write" | "store-delete" => Some("ISOLATED_STORAGE"),
        "open" | "write-blob" => Some("FILE"),
        "start" => Some("BACKGROUND_TASK"),
        "log" => Some("TELEMETRY"),
        "ui-message" => Some("UI_MESSAGE"),
        "ui-confirm" => Some("UI_CONFIRM"),
        "ui-error" => Some("UI_ERROR"),
        "ui-window-open" => Some("UI_WINDOW_OPEN"),
        // G26: a client file picker / download prompt, and a progress window.
        // Their own types, so the ordering engine's UI_WINDOW_OPEN grading is
        // unchanged; `prove … reaches-ui` counts both.
        "ui-file-dialog" => Some("UI_FILE_DIALOG"),
        "ui-progress" => Some("UI_PROGRESS"),
        "error-throw" => Some("ERROR_THROW"),
        // G20: a record lookup or write whose Boolean is discarded, TestField,
        // FieldError.
        // Not ERROR_THROW: the ordering engine grades that as an explicit Error.
        "error-implicit" => Some("ERROR_IMPLICIT"),
        _ => None,
    }
}

/// The capability fact shape digest reads — the snapshot's `SnapshotCapabilityFact`.
/// We read straight off the composed snapshot (no re-projection).
type Fact = crate::engine::l5::snapshot::SnapshotCapabilityFact;

/// An effect's type: [`map_op`] of its op, except a `Hyperlink(url)`, whose op is
/// the file family's `open` but whose resource kind is `ui` (G15): it opens the
/// URL in the user's browser, which is UI, not file I/O. It is `UI_HYPERLINK`, so
/// `prove … reaches-ui` counts it and the ordering engine no longer grades it as
/// file I/O inside a transaction (it is not in `ORDERING_RELEVANT`).
pub(crate) fn effect_type_of(fact: &Fact) -> Option<&'static str> {
    effect_type_of_op(fact.op(), fact.resource_kind())
}

/// [`effect_type_of`] by a fact's op and resource kind (ENG-762: the derived fold's
/// `KIND_TYPES` bits read it too).
pub(crate) fn effect_type_of_op(op: &str, resource_kind: &str) -> Option<&'static str> {
    if op == "open" && resource_kind == "ui" {
        return Some("UI_HYPERLINK");
    }
    map_op(op)
}

/// `resourceDisplayOf` (effect-taxonomy.ts).
fn resource_display_of(
    fact: &Fact,
    stable_id_to_display: &HashMap<String, String>,
) -> Option<String> {
    resource_display_by(
        fact.resource_kind(),
        fact.resource_id()?,
        stable_id_to_display,
    )
}

/// [`resource_display_of`] by resource kind and id (ENG-762: a conditional row's).
fn resource_display_by(
    kind: &str,
    rid: &str,
    stable_id_to_display: &HashMap<String, String>,
) -> Option<String> {
    if kind == "table" {
        let parts: Vec<&str> = rid.split('/').collect();
        if parts.len() == 3 && parts[1] == "table" {
            let stable = format!("{}:Table:{}", parts[0], parts[2]);
            if let Some(name) = stable_id_to_display.get(&stable)
                && !name.is_empty()
            {
                return Some(name.clone());
            }
        }
        return None;
    }
    if kind == "event" {
        let marker = "/event/";
        if let Some(idx) = rid.rfind(marker) {
            let name = &rid[idx + marker.len()..];
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
        return None;
    }
    None
}

/// `effectDetailOf` (effect-taxonomy.ts). Returns an ORDERED list of (key, value)
/// pairs in insertion order: resourceId, resourceDisplay, (eventClass|method|storageOp), fileOp.
/// ENG-809: `possible` after a `method` that isn't proved to be sent (`l4::http_choice`).
fn effect_detail_of(
    fact: &Fact,
    stable_id_to_display: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let mut detail: Vec<(String, String)> = Vec::new();

    if let Some(rid) = fact.resource_id() {
        detail.push(("resourceId".to_string(), rid.to_string()));
    }

    if let Some(display) = resource_display_of(fact, stable_id_to_display) {
        detail.push(("resourceDisplay".to_string(), display));
    }

    match fact.extra() {
        Some(SnapCapabilityExtra::Event { event_class, .. }) => {
            // `fact.extra.eventClass !== undefined` — always present on the event variant.
            detail.push(("eventClass".to_string(), event_class.clone()));
        }
        Some(SnapCapabilityExtra::Http {
            method, possible, ..
        }) => {
            detail.push(("method".to_string(), method.clone()));
            if *possible {
                detail.push(("possible".to_string(), "true".to_string()));
            }
        }
        Some(SnapCapabilityExtra::Storage { .. }) => {
            detail.push(("storageOp".to_string(), fact.op().to_string()));
        }
        _ => {}
    }

    if fact.resource_kind() == "file" {
        detail.push(("fileOp".to_string(), fact.op().to_string()));
    }

    detail
}

// ===========================================================================
// indexes.ts — buildFingerprintIndexes (ordered buckets, no HashMap-iteration-to-output)
// ===========================================================================

const ROUTINE_ID_SEPARATOR: char = '#';

fn is_routine_stable_id(id: &str) -> bool {
    id.contains(ROUTINE_ID_SEPARATOR)
}

pub(crate) struct FingerprintIndexes<'a> {
    stable_id_to_display: HashMap<String, String>,
    routine_display_by_id: HashMap<String, String>,
    /// Per-from ordered edge bucket (source array order PRESERVED). ENG-117:
    /// FxHash. Its whole-map passes are order-free: each bucket sorted in
    /// place, and an `into_iter` into another map.
    outgoing_edges: FxHashMap<String, Vec<&'a SnapshotGraphEdge>>,
    /// Reverse of `outgoing_edges`: incoming_edges[to] = list of `from` node ids that
    /// have at least one edge pointing to `to`. Read by the per-fact depth check
    /// (`carrier_behind_frontier`), a reverse reachability walk that needs only the
    /// predecessor nodes, not the edges.
    incoming_edges: HashMap<String, Vec<String>>,
    /// Per-subject ordered fact bucket (direct ∪ inherited, source order PRESERVED).
    facts_by_routine: HashMap<String, Vec<&'a Fact>>,
    direct_facts_by_routine: HashMap<String, Vec<&'a Fact>>,
    /// DIRECT facts indexed by `(op, resource_kind)` — the strict prefix of
    /// `fact_equivalent` (which REQUIRES `op` and `resource_kind` equal). The
    /// carrier set (`CarrierCache`) looks up only the candidates sharing the
    /// target fact's `(op, kind)` instead of scanning EVERY routine's direct
    /// facts. Built once per snapshot.
    direct_facts_by_op_kind: HashMap<(String, String), Vec<&'a Fact>>,
    coverage_by_routine: HashMap<String, &'a crate::engine::l5::snapshot::SnapshotCoverageRecord>,
    callsite_by_id: HashMap<String, &'a crate::engine::l5::snapshot::SnapshotCallsiteEvidence>,
    operation_by_id: HashMap<String, &'a crate::engine::l5::snapshot::SnapshotOperationEvidence>,
    event_display_by_id: HashMap<String, String>,
    /// #69 D3: the producer solve (`CapabilitySnapshot::pd_solution`), plus the
    /// edges its links index and the facts its states index. Read only by
    /// [`enumerate_proofs`].
    pd: &'a PdArena,
    typed_edges: &'a [SnapshotGraphEdge],
    capability_facts: &'a [Fact],
    /// Rule B (spec §14.3.5): the tree's dependency routines; `None` = off.
    boundary: Option<&'a crate::engine::l5::snapshot::BoundaryRule>,
    /// Rule B, final panel F1-O4: a boundary identity that enters SEVERAL
    /// dependency routines (an interface dispatch, a multi-candidate call, an
    /// operation firing several triggers) → every `<App>.<Routine>` it
    /// enters, sorted and `, `-joined. An identity with one target is absent.
    boundary_displays: HashMap<String, String>,
    /// Rule B: every crossing by boundary identity (MCP output wave 2,
    /// W2-0a); empty off rule B.
    crossings: HashMap<String, Arc<Crossing>>,
    /// ENG-762 stage (d): the tree's configured edges (`TreeConfigured::edges`, indices into
    /// `typed_edges`). Every walk over `outgoing_edges` / `incoming_edges` and the crossings
    /// is a CODE walk, so they leave these out; `None` when the tree has none.
    configured_edges: Option<&'a FxHashSet<usize>>,
    /// ENG-762: the configured edges by `from`, read only by the conditional rows'
    /// witnesses ([`conditional_effects`]).
    configured_out: FxHashMap<&'a str, Vec<&'a SnapshotGraphEdge>>,
    /// ENG-762: the dispatchers' direct facts at a configured site (`TreeConfigured::facts`),
    /// by subject: left out of the three fact maps above (never a code row of the dispatcher,
    /// never a carrier of a code row), read only by the conditional rows' witnesses.
    configured_direct: HashMap<&'a str, Vec<&'a Fact>>,
}

impl FingerprintIndexes<'_> {
    /// Under rule B, whether a witness ends on entering `routine`.
    fn is_dependency(&self, routine: &str) -> bool {
        self.boundary
            .is_some_and(|b| b.dependency_app.contains_key(routine))
    }

    /// ENG-1303: for the HTTP call `site` whose method a parameter chooses: whether `root` sends with
    /// it only possibly, or `None` when its value rules that out. `None` for any other fact.
    fn sends(&self, root: &str, site: &Fact) -> Option<Option<bool>> {
        if site.resource_kind() != "http" {
            return None;
        }
        let sends = self.pd.sends.get(site.witness_callsite_id()?)?;
        Some(sends.callers.get(root).map(|c| c.0))
    }

    /// ENG-1303: the shortest ways, at most `limit`, on which `root` sends with `site`, a call that
    /// [`Self::sends`] knows. A shorter way may pass another value. None through a dependency, where
    /// a path ends.
    fn ways_to_send(&self, root: &str, site: &Fact, limit: usize) -> Vec<SendWay<'_>> {
        let sends = site
            .witness_callsite_id()
            .and_then(|s| self.pd.sends.get(s));
        let Some(sends) = sends else {
            return Vec::new();
        };
        let Some((root, (_, starts))) = sends.callers.get_key_value(root) else {
            return Vec::new();
        };
        let arrived = |ix: &StateIx| !sends.on[ix].iter().any(|s| s.nearer);
        // The steps from a state, with their edges, that a path can show.
        let steps = |from: &str, ix: StateIx| {
            let edges = self.outgoing_edges.get(from);
            (sends.on[&ix].iter())
                .filter(|s| !self.is_dependency(&s.to))
                .filter_map(|s| {
                    let over = edges.into_iter().flatten().copied().find(|e| {
                        edge_has_hop(e)
                            && edge_to(e) == Some(&*s.to)
                            && edge_callsite_id(e) == s.callsite.as_deref()
                    });
                    Some((&*s.to, s.state, over?))
                })
                .collect::<Vec<_>>()
        };
        // Each state in the first round that reaches it, up to the first round with one that arrives.
        // Not by `nearer`, which counts the steps through dependencies too.
        let mut rounds: Vec<Vec<(&str, StateIx)>> =
            vec![starts.iter().map(|&ix| (&**root, ix)).collect()];
        let mut seen: std::collections::HashSet<StateIx> = starts.iter().copied().collect();
        loop {
            let last = &rounds[rounds.len() - 1];
            if last.iter().any(|(_, ix)| arrived(ix)) {
                break;
            }
            let next: Vec<_> = (last.iter())
                .flat_map(|&(from, ix)| steps(from, ix))
                .filter(|&(_, state, _)| seen.insert(state))
                .map(|(to, state, _)| (to, state))
                .collect();
            if next.is_empty() || rounds.len() > MAX_DEPTH {
                return Vec::new();
            }
            rounds.push(next);
        }
        // Back from there: only the states on a shortest way, so that no other one uses up `limit`.
        let mut ahead: std::collections::HashSet<StateIx> = std::collections::HashSet::new();
        for (n, round) in rounds.iter_mut().rev().enumerate() {
            round.retain(|&(from, ix)| match n {
                0 => arrived(&ix),
                _ => steps(from, ix).iter().any(|s| ahead.contains(&s.1)),
            });
            ahead = round.iter().map(|r| r.1).collect();
        }
        let mut ways: Vec<(&str, StateIx, SendWay<'_>)> = (rounds[0].iter())
            .map(|&(from, ix)| (from, ix, Vec::new()))
            .collect();
        for round in &rounds[1..] {
            let mut next = Vec::new();
            for (from, ix, way) in &ways {
                for (to, state, e) in steps(from, *ix) {
                    if next.len() < limit && round.contains(&(to, state)) {
                        next.push((to, state, [way.clone(), vec![vec![e]]].concat()));
                    }
                }
            }
            ways = next;
        }
        ways.into_iter().map(|(_, _, way)| way).collect()
    }

    /// ENG-1303: every call (caller, call site, called routine) over which `root` sends with one of
    /// `sites`, calls that [`Self::sends`] knows.
    fn calls_to_send<'s>(&'s self, root: &str, sites: &[&Fact]) -> SendCalls<'s> {
        let mut calls = SendCalls::new();
        for site in sites {
            let sends = site
                .witness_callsite_id()
                .and_then(|s| self.pd.sends.get(s));
            let Some((sends, (from, (_, states)))) =
                sends.and_then(|s| Some((s, s.callers.get_key_value(root)?)))
            else {
                continue;
            };
            let mut open: Vec<(&str, StateIx)> = states.iter().map(|&ix| (&**from, ix)).collect();
            let mut seen = std::collections::HashSet::new();
            while let Some((from, ix)) = open.pop() {
                if seen.insert(ix) {
                    for step in &sends.on[&ix] {
                        let sites = calls.entry((from, &*step.to)).or_default();
                        sites.push(step.callsite.as_deref());
                        open.push((&step.to, step.state));
                    }
                }
            }
        }
        calls
    }
}

/// Whether a read of a tree applies rule B (spec 2026-10-23 §14.3.5): `On`, the
/// tree's own rule (`CapabilitySnapshot::boundary`); `Off`, none, so a witness
/// follows the code into every app (G31: a root inside a dependency). A
/// parameter of the read, never a change to the tree (context-server design
/// r3 §13 item 3): a tree read by several requests is never mutated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryMode {
    On,
    Off,
}

impl BoundaryMode {
    /// The rule a read of `snap` applies.
    fn rule(self, snap: &CapabilitySnapshot) -> Option<&crate::engine::l5::snapshot::BoundaryRule> {
        match self {
            BoundaryMode::On => snap.boundary.as_ref(),
            BoundaryMode::Off => None,
        }
    }
}

pub(crate) fn build_fingerprint_indexes(snap: &CapabilitySnapshot) -> FingerprintIndexes<'_> {
    build_fingerprint_indexes_in(snap, BoundaryMode::On)
}

/// [`build_fingerprint_indexes`] under `boundary`.
fn build_fingerprint_indexes_in(
    snap: &CapabilitySnapshot,
    boundary: BoundaryMode,
) -> FingerprintIndexes<'_> {
    let mut stable_id_to_display: HashMap<String, String> = HashMap::new();
    let mut routine_display_by_id: HashMap<String, String> = HashMap::new();

    for i in 0..snap.identities.stable_ids.len() {
        let id = snap
            .identities
            .stable_ids
            .get(i)
            .cloned()
            .unwrap_or_default();
        let display = snap
            .identities
            .display_names
            .get(i)
            .cloned()
            .unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        stable_id_to_display.insert(id.clone(), display.clone());
        if is_routine_stable_id(&id) {
            routine_display_by_id.insert(id.clone(), display.clone());
        }
    }

    // outgoingEdges[from] ← typedEdges, ORDER PRESERVED (source array order).
    // incomingEdges[to] ← set of `from` ids — the reverse graph, built in the same pass.
    let mut outgoing_edges: FxHashMap<String, Vec<&SnapshotGraphEdge>> = FxHashMap::default();
    let mut incoming_edges: HashMap<String, Vec<String>> = HashMap::new();
    // ENG-762: a configured edge is no step of a code walk; it is kept apart.
    let configured_edges = &*snap.configured.edges;
    let mut configured_out: FxHashMap<&str, Vec<&SnapshotGraphEdge>> = FxHashMap::default();
    for (i, edge) in snap.typed_edges.iter().enumerate() {
        if configured_edges.contains(&i) {
            configured_out
                .entry(edge_from(edge))
                .or_default()
                .push(edge);
            continue;
        }
        let from = edge_from(edge).to_string();
        outgoing_edges.entry(from.clone()).or_default().push(edge);
        if let Some(to) = edge_to(edge) {
            incoming_edges.entry(to.to_string()).or_default().push(from);
        }
    }
    // Pre-sort each node's out-edges by `edge_compare` ONCE here (shared across the
    // whole analyze) instead of cloning+sorting per BFS state in
    // `reconstruct_witness_paths`. Behavior-identical: the witness BFS expanded
    // `out.clone().sort(edge_compare)` per state — same total order, computed once.
    for v in outgoing_edges.values_mut() {
        v.sort_by(|a, b| edge_compare(a, b));
    }

    // factsByRoutine ← capabilityFacts; directFactsByRoutine ← provenance=="direct".
    let mut facts_by_routine: HashMap<String, Vec<&Fact>> = HashMap::new();
    let mut direct_facts_by_routine: HashMap<String, Vec<&Fact>> = HashMap::new();
    let mut direct_facts_by_op_kind: HashMap<(String, String), Vec<&Fact>> = HashMap::new();
    let mut configured_direct: HashMap<&str, Vec<&Fact>> = HashMap::new();
    for fact in &snap.capability_facts {
        // ENG-762: a dispatcher's fact at a configured site is no code row (F1).
        if fact.provenance() == "direct" && snap.configured.holds_fact(fact) {
            configured_direct
                .entry(fact.subject())
                .or_default()
                .push(fact);
            continue;
        }
        facts_by_routine
            .entry(fact.subject().to_string())
            .or_default()
            .push(fact);
        if fact.provenance() == "direct" {
            direct_facts_by_routine
                .entry(fact.subject().to_string())
                .or_default()
                .push(fact);
            direct_facts_by_op_kind
                .entry((fact.op().to_string(), fact.resource_kind().to_string()))
                .or_default()
                .push(fact);
        }
    }

    let mut coverage_by_routine: HashMap<
        String,
        &crate::engine::l5::snapshot::SnapshotCoverageRecord,
    > = HashMap::new();
    for rec in snap.coverage.iter() {
        coverage_by_routine.insert(rec.subject.clone(), rec);
    }

    let mut callsite_by_id: HashMap<
        String,
        &crate::engine::l5::snapshot::SnapshotCallsiteEvidence,
    > = HashMap::new();
    for cs in &snap.callsite_index {
        callsite_by_id.insert(cs.callsite_id.clone(), cs);
    }

    let mut operation_by_id: HashMap<
        String,
        &crate::engine::l5::snapshot::SnapshotOperationEvidence,
    > = HashMap::new();
    for op in &snap.operation_index {
        operation_by_id.insert(op.operation_id.clone(), op);
    }

    // eventDisplayById ← publisher event declarations; eventName = eventId.split("::")[1].
    let mut event_display_by_id: HashMap<String, String> = HashMap::new();
    for decl in snap.event_declarations.iter() {
        if decl.kind != "publisher" {
            continue;
        }
        let parts: Vec<&str> = decl.event_id.split("::").collect();
        let event_name = parts
            .get(1)
            .map(|s| s.to_string())
            .unwrap_or_else(|| decl.event_id.clone());
        event_display_by_id.insert(decl.event_id.clone(), event_name);
    }

    let mut idx = FingerprintIndexes {
        stable_id_to_display,
        routine_display_by_id,
        direct_facts_by_op_kind,
        outgoing_edges,
        incoming_edges,
        facts_by_routine,
        direct_facts_by_routine,
        coverage_by_routine,
        callsite_by_id,
        operation_by_id,
        event_display_by_id,
        pd: &snap.pd_solution,
        typed_edges: &snap.typed_edges,
        capability_facts: &snap.capability_facts,
        boundary: boundary.rule(snap),
        boundary_displays: HashMap::new(),
        crossings: HashMap::new(),
        configured_edges: (!configured_edges.is_empty()).then_some(configured_edges),
        configured_out,
        configured_direct,
    };
    if idx.boundary.is_some() {
        // MCP output wave 2 (W2-0a): the crossings, and from their targets
        // the displays of a boundary identity that enters several dependency
        // routines.
        let crossings = build_crossings(&idx);
        idx.boundary_displays = crossings
            .iter()
            .filter_map(|(id, c)| {
                let d: BTreeSet<String> = c
                    .targets
                    .iter()
                    .map(|t| boundary_display(t, &idx))
                    .collect();
                (d.len() > 1).then(|| (id.clone(), d.into_iter().collect::<Vec<_>>().join(", ")))
            })
            .collect();
        idx.crossings = crossings;
    }
    idx
}

// ---------------------------------------------------------------------------
// SnapshotGraphEdge accessors digest needs (the snapshot's accessors are private).
// ---------------------------------------------------------------------------

fn edge_kind(e: &SnapshotGraphEdge) -> &str {
    e.edge_kind()
}

pub(crate) fn edge_from(e: &SnapshotGraphEdge) -> &str {
    e.edge_from()
}

/// `to` endpoint. None only for object-run-unresolved (no `to`).
pub(crate) fn edge_to(e: &SnapshotGraphEdge) -> Option<&str> {
    e.edge_to()
}

/// callsiteId for a call-family edge (event-dispatch and implicit-trigger have
/// none → None).
fn edge_callsite_id(e: &SnapshotGraphEdge) -> Option<&str> {
    e.edge_callsite_id()
}

/// The identity of an inherited fact's first hop (#96 D5, #98 D2): the firing
/// operation of an implicit-trigger edge, the INTERNAL event id of an
/// event-dispatch edge, or the call site of a call-family edge. `retag` sets
/// all three from the same edge, so at most one is present, except on a
/// table-event edge (F1), which carries both its raising operation and its
/// event: [`FirstHop::OpEvent`], so the op's implicit-trigger edges never pass
/// for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstHop<'a> {
    Op(&'a str),
    Event(&'a str),
    Callsite(&'a str),
    OpEvent(&'a str, &'a str),
}

impl FirstHop<'_> {
    /// The id itself (the `first-hop-not-found` detail).
    fn id(self) -> String {
        match self {
            FirstHop::Op(s) | FirstHop::Event(s) | FirstHop::Callsite(s) => s.to_string(),
            FirstHop::OpEvent(op, ev) => format!("{op} {ev}"),
        }
    }
}

/// The ONE reader of a fact's first-hop ids (#98 D2), precedence op (with the
/// event too: a table event), then event, then call site. `None` when the fact
/// has no op, event or call-site id (a direct fact with a callsite witness
/// returns `Some(Callsite)`; only Case C, reached for inherited facts, acts on
/// it).
fn fact_first_hop(f: &Fact) -> Option<FirstHop<'_>> {
    if let Some(op) = f.witness_first_hop_operation_id() {
        Some(match f.witness_first_hop_event_id() {
            Some(ev) => FirstHop::OpEvent(op, ev),
            None => FirstHop::Op(op),
        })
    } else if let Some(ev) = f.witness_first_hop_event_id() {
        Some(FirstHop::Event(ev))
    } else {
        f.witness_callsite_id().map(FirstHop::Callsite)
    }
}

/// Does `e` carry `fact`'s first hop? (#96 D5, #98 D2) By the firing
/// operation, the dispatched event, or the call site, per [`fact_first_hop`].
/// `false` when the fact has none.
fn is_first_hop(e: &SnapshotGraphEdge, fact: &Fact) -> bool {
    match fact_first_hop(fact) {
        Some(FirstHop::Op(op)) => e.edge_operation_id() == Some(op),
        Some(FirstHop::OpEvent(op, ev)) => {
            e.edge_operation_id() == Some(op) && e.edge_event_id() == Some(ev)
        }
        Some(FirstHop::Event(ev)) => e.edge_event_id() == Some(ev),
        Some(FirstHop::Callsite(cs)) => edge_callsite_id(e) == Some(cs),
        None => false,
    }
}

/// `edgeCompare` (witness.ts:542): kind, then String(callsiteId??""), then String(to??"").
/// Chained `.cmp` (stable). All ordinal.
///
/// **Stability note (witness.ts:542 / V8-stable-preserves-equal-key-order, matches Rust
/// stable sort_by):** the TS comparator uses `?-1:1` (never returns 0), but an empirical
/// 2000-array V8 stress test confirmed that V8's Array.sort preserves insertion order for
/// equal keys under this comparator — identical to Rust's `stable sort_by` returning
/// `Equal`. The current `.cmp` is therefore CORRECT; do NOT change it to `?-1:1`.
fn edge_compare(a: &SnapshotGraphEdge, b: &SnapshotGraphEdge) -> std::cmp::Ordering {
    let ka = edge_kind(a);
    let kb = edge_kind(b);
    if ka != kb {
        return ka.cmp(kb);
    }
    let csa = edge_callsite_id(a).unwrap_or("");
    let csb = edge_callsite_id(b).unwrap_or("");
    if csa != csb {
        return csa.cmp(csb);
    }
    let toa = edge_to(a).unwrap_or("");
    let tob = edge_to(b).unwrap_or("");
    toa.cmp(tob)
}

// ===========================================================================
// witness.ts — WitnessHop union + reconstructWitnessPaths
// ===========================================================================

const HARD_PATH_CAP: usize = 256;
const MAX_DEPTH: usize = 64;
/// The producer proofs' expansion limit (`enumerate_proofs`). The DAG witness
/// has none (spec §14.3.2).
const MAX_STATES: usize = 25_000;
/// The via paths an effect prints.
const MAX_VIA_PATHS: usize = 3;

/// Internal WitnessHop union (witness.ts). Field set per the TS literal.
#[derive(Debug, Clone)]
enum WitnessHop {
    Call {
        routine_id: String,
        routine_display: String,
        callee_display: String,
        callsite_id: String,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    ObjectRun {
        routine_id: String,
        routine_display: String,
        target_display: Option<String>,
        resolved: bool,
        callsite_id: Option<String>,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
        /// B6 round 2: `Maybe` when the run may finish without running
        /// `routine_id` (a report's `OnAfterGetRecord`, …). Internal: read by
        /// the conditionality arm only, not in the hop's JSON.
        fires: Option<TriggerFires>,
    },
    EventDispatch {
        routine_id: String,
        routine_display: String,
        event_id: String,
        event_display: String,
    },
    VariableTypedCall {
        routine_id: String,
        routine_display: String,
        receiver_type: String,
        callee_display: Option<String>,
        callsite_id: String,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
        /// B6 round 2: as [`WitnessHop::ObjectRun`]'s, for a run through an
        /// object variable (`Rep.SaveAsPdf(…)`).
        fires: Option<TriggerFires>,
    },
    InterfaceDispatch {
        routine_id: String,
        routine_display: String,
        interface_name: String,
        candidate_count: usize,
        callee_display: Option<String>,
        callsite_id: String,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// #96 D5: a record operation firing a trigger. `operation_id` is internal:
    /// the conditionality arm looks up its control context; the JSON hop does
    /// not carry it (N5). The anchor is the operation's.
    ImplicitTrigger {
        routine_id: String,
        routine_display: String,
        operation_id: String,
        trigger_kind: String,
        fires: TriggerFires,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// ENG-691: a `[Test]` routine's handler, run by the test runner (no call site, no
    /// event). `operation_id`: the synthetic `<test>#handler#<name>` site (review r1: ordering
    /// keys the link by it).
    TestHandler {
        routine_id: String,
        routine_display: String,
        operation_id: String,
    },
    /// ENG-691: a builtin call, or (ENG-837) a page run, raising a platform event that
    /// `routine_id` subscribes to. Keeps
    /// the raising call's site (review r1: ordering and conditionality read it).
    PlatformEvent {
        routine_id: String,
        routine_display: String,
        event_id: String,
        event_display: String,
        callsite_id: String,
        /// `Maybe` when the call only may raise the event (review r2): read by the
        /// conditionality arm only, not in the hop's JSON.
        fires: TriggerFires,
    },
    Terminal {
        evidence_kind: TerminalKind,
        operation_id: Option<String>,
        callsite_id: Option<String>,
        #[allow(dead_code)]
        display_text: String,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TerminalKind {
    Operation,
    Callsite,
    Synthetic,
}

impl WitnessHop {
    /// `hop.routineId` — the edge destination for every non-terminal hop kind.
    fn routine_id(&self) -> Option<&str> {
        match self {
            WitnessHop::Call { routine_id, .. }
            | WitnessHop::ObjectRun { routine_id, .. }
            | WitnessHop::EventDispatch { routine_id, .. }
            | WitnessHop::VariableTypedCall { routine_id, .. }
            | WitnessHop::InterfaceDispatch { routine_id, .. }
            | WitnessHop::ImplicitTrigger { routine_id, .. }
            | WitnessHop::TestHandler { routine_id, .. }
            | WitnessHop::PlatformEvent { routine_id, .. } => Some(routine_id),
            WitnessHop::Terminal { .. } => None,
        }
    }
}

/// A raw witness path. Hops are shared (`Rc`): the BFS's paths share long
/// prefixes, and up to `HARD_PATH_CAP` paths walk the same arena nodes, so each
/// hop is built once and every path through it holds a pointer.
#[derive(Debug, Clone, Default)]
struct WitnessPath {
    hops: Vec<Rc<WitnessHop>>,
    /// Hops of equal-JSON parallel edges beside `hops[i]`, as `(i, hop)`: the
    /// same projected step, read only for conditionality, where the least
    /// restrictive edge of a step counts (#69 D3).
    alternatives: Vec<(usize, Rc<WitnessHop>)>,
}

/// Outcome of `reconstruct_witness_paths`: raw (un-projected) paths plus the
/// `truncated`/`incomplete` flags and the `(kind, detail)` diagnostic pairs.
struct WitnessOutcomeExt {
    paths: Vec<WitnessPath>,
    truncated: bool,
    incomplete: bool,
    /// #69 D3: a state or depth limit cut the enumeration (the proofs' state
    /// limit, or either depth limit), so a non-empty path set is not known to
    /// be complete. The ONLY part of `incomplete` digest folds into
    /// `viaPathsTruncated`: missing evidence and empty path sets also set
    /// `incomplete`, and are not folded.
    limit_hit: bool,
    /// Internal diagnostics (kind, optional detail). Forwarded by
    /// `reconstruct_witness_paths_pub` as `WitnessDiagnosticPub`.
    diagnostics: Vec<(String, Option<String>)>,
    /// Case C only: `paths[i]` already projected — exactly
    /// `project_path(&paths[i], root, root_display, idx)` — built from the
    /// root's [`HopCache`]. `None` for the other cases, whose paths the caller
    /// projects itself.
    projected: Option<Vec<ProjPath>>,
    /// Case C only: raw paths with the same key as a returned one (another
    /// terminal behind an equal projection). Read only for conditionality,
    /// where the least restrictive wins (#69 D3). Never a boundary path's.
    twins: Vec<WitnessPath>,
    /// Case C under rule B (spec §14.3.5): `ends[i]` is the boundary `paths[i]`
    /// was cut at. Empty (no boundary) everywhere else.
    ends: Vec<Option<Rc<BoundaryEnd>>>,
}

/// A rule-B boundary (spec §14.3.5 item 2): its identity (`cs:` call site,
/// else `op:` firing operation, else `ev:` event) and `<App>.<Routine>`, the
/// dependency routine it enters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BoundaryEnd {
    id: String,
    display: String,
}

/// A crossing's identity, typed (MCP output wave 2 design §3.3): the call
/// site of a call, object run or dispatch, the firing operation of an
/// implicit trigger, or the event of an event dispatch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CrossingSite {
    Callsite(String),
    Operation(String),
    Event(String),
}

impl CrossingSite {
    /// The site of edge `e` (a boundary edge has one).
    fn of(e: &SnapshotGraphEdge) -> CrossingSite {
        match e {
            // F1: a table event leaves from its raising operation.
            // ENG-691: a test's handler leaves from its synthetic site (no call site).
            SnapshotGraphEdge::ImplicitTrigger { operation_id, .. }
            | SnapshotGraphEdge::TableEvent { operation_id, .. }
            | SnapshotGraphEdge::TestHandler { operation_id, .. } => {
                CrossingSite::Operation(operation_id.clone())
            }
            // ENG-691: a platform event leaves from its raising call's site.
            SnapshotGraphEdge::PlatformEvent { callsite_id, .. } => {
                CrossingSite::Callsite(callsite_id.clone())
            }
            SnapshotGraphEdge::EventDispatch { event_id, .. } => {
                CrossingSite::Event(event_id.clone())
            }
            _ => CrossingSite::Callsite(
                edge_callsite_id(e)
                    .expect("a call-family edge has a call site")
                    .to_string(),
            ),
        }
    }

    /// The site whose guards the literal pass reads: a call site or a firing
    /// operation; `None` for an event (an event edge has no guard).
    #[must_use]
    pub fn guarded_id(&self) -> Option<&str> {
        match self {
            CrossingSite::Callsite(s) | CrossingSite::Operation(s) => Some(s),
            CrossingSite::Event(_) => None,
        }
    }
}

/// One edge of a crossing's typed edge set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CrossingEdge {
    /// The primary routine the edge leaves (stable id).
    pub from: String,
    /// The dependency routine it enters (stable id).
    pub to: String,
    /// The snapshot edge kind (`direct-call`, `event-dispatch`, …).
    pub kind: String,
    pub site: CrossingSite,
}

/// Where a crossing's edges leave from in source (`source_unit_id`, line,
/// column; 0-based as the snapshot keeps them).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SiteAnchor {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// A rule-B crossing (MCP output wave 2 design §3.3, W2-0a): every edge from
/// a primary routine into a dependency routine that shares one boundary
/// identity. Membership is `(from, to, site)` in [`Self::edges`], never the
/// bare site id: an interface dispatch, object run or event can have several
/// targets sharing one site id, and a target that is a workspace routine is no
/// crossing at all. Read-side only: nothing serialized reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crossing {
    /// The boundary identity: `cs:<call site>`, `op:<operation>`, `ev:<event>`.
    pub id: String,
    pub site: CrossingSite,
    /// The typed edge set, sorted.
    pub edges: Vec<CrossingEdge>,
    /// The distinct dependency targets of `edges`, sorted.
    pub targets: Vec<String>,
    /// The distinct source anchors of `edges`, in edge order: one for a call
    /// or a trigger; one per publish site of an `ev:` crossing.
    pub sites: Vec<SiteAnchor>,
}

impl Crossing {
    /// Whether the edge `from → to` at `site` is one of this crossing's.
    #[must_use]
    pub fn contains(&self, from: &str, to: &str, site: &CrossingSite) -> bool {
        self.edges
            .iter()
            .any(|e| e.from == from && e.to == to && &e.site == site)
    }

    /// The crossing `id` made of `edges` (its boundary edges, in edge order).
    fn build(id: String, edges: &[&SnapshotGraphEdge], idx: &FingerprintIndexes) -> Crossing {
        let site = CrossingSite::of(edges[0]);
        let mut typed: Vec<CrossingEdge> = edges
            .iter()
            .map(|&e| CrossingEdge {
                from: edge_from(e).to_string(),
                to: edge_to(e)
                    .expect("a boundary edge has a target")
                    .to_string(),
                kind: edge_kind(e).to_string(),
                site: CrossingSite::of(e),
            })
            .collect();
        typed.sort();
        typed.dedup();
        let mut targets: Vec<String> = typed.iter().map(|e| e.to.clone()).collect();
        targets.sort();
        targets.dedup();
        let mut sites: Vec<SiteAnchor> = Vec::new();
        for &e in edges {
            let WitnessHop::Terminal {
                source_file,
                line,
                column,
                ..
            } = boundary_terminal(e, idx).1
            else {
                unreachable!("a boundary terminal is a terminal hop")
            };
            let a = SiteAnchor {
                file: source_file,
                line,
                column,
            };
            if !sites.contains(&a) {
                sites.push(a);
            }
        }
        Crossing {
            id,
            site,
            edges: typed,
            targets,
            sites,
        }
    }
}

/// Every rule-B crossing of `idx`'s edges, by boundary identity (design
/// §3.3): the edges from a primary routine into a dependency routine, grouped
/// by the identity [`boundary_terminal`] gives them.
fn build_crossings(idx: &FingerprintIndexes) -> HashMap<String, Arc<Crossing>> {
    let mut by_id: HashMap<String, Vec<&SnapshotGraphEdge>> = HashMap::new();
    for (i, e) in idx.typed_edges.iter().enumerate() {
        // ENG-762: a crossing is a step of a code path; a configured edge is none.
        if idx.configured_edges.is_some_and(|c| c.contains(&i)) {
            continue;
        }
        if !idx.is_dependency(edge_from(e)) && edge_to(e).is_some_and(|t| idx.is_dependency(t)) {
            by_id
                .entry(boundary_terminal(e, idx).0.id)
                .or_default()
                .push(e);
        }
    }
    by_id
        .into_iter()
        .map(|(id, edges)| {
            let c = Crossing::build(id.clone(), &edges, idx);
            (id, Arc::new(c))
        })
        .collect()
}

/// `buildDirectTerminal` (witness.ts).
fn build_direct_terminal(
    evidence_kind: TerminalKind,
    witness_id: &str,
    op_ev: Option<&crate::engine::l5::snapshot::SnapshotOperationEvidence>,
    cs_ev: Option<&crate::engine::l5::snapshot::SnapshotCallsiteEvidence>,
) -> WitnessHop {
    match evidence_kind {
        TerminalKind::Operation => {
            let display_text = op_ev
                .map(|e| e.display_text.clone())
                .unwrap_or_else(|| witness_id.to_string());
            WitnessHop::Terminal {
                evidence_kind: TerminalKind::Operation,
                operation_id: Some(witness_id.to_string()),
                callsite_id: None,
                display_text,
                source_file: op_ev.map(|e| e.source_file.to_string()),
                line: op_ev.map(|e| e.start_line),
                column: op_ev.map(|e| e.start_column),
            }
        }
        TerminalKind::Callsite => {
            let display_text = cs_ev
                .map(|e| e.callee_display.clone())
                .unwrap_or_else(|| witness_id.to_string());
            WitnessHop::Terminal {
                evidence_kind: TerminalKind::Callsite,
                operation_id: None,
                callsite_id: Some(witness_id.to_string()),
                display_text,
                source_file: cs_ev.map(|e| e.source_file.to_string()),
                line: cs_ev.map(|e| e.start_line),
                column: cs_ev.map(|e| e.start_column),
            }
        }
        TerminalKind::Synthetic => unreachable!("build_direct_terminal not called for synthetic"),
    }
}

/// `terminalHopFromFact` (witness.ts) — terminal for the matched direct fact.
fn terminal_hop_from_fact(fact: &Fact, idx: &FingerprintIndexes) -> WitnessHop {
    if let Some(wo) = fact.witness_operation_id() {
        let ev = idx.operation_by_id.get(wo).copied();
        return WitnessHop::Terminal {
            evidence_kind: TerminalKind::Operation,
            operation_id: Some(wo.to_string()),
            callsite_id: None,
            display_text: ev
                .map(|e| e.display_text.clone())
                .unwrap_or_else(|| wo.to_string()),
            source_file: ev.map(|e| e.source_file.to_string()),
            line: ev.map(|e| e.start_line),
            column: ev.map(|e| e.start_column),
        };
    }
    if let Some(wc) = fact.witness_callsite_id() {
        let ev = idx.callsite_by_id.get(wc).copied();
        return WitnessHop::Terminal {
            evidence_kind: TerminalKind::Callsite,
            operation_id: None,
            callsite_id: Some(wc.to_string()),
            display_text: ev
                .map(|e| e.callee_display.clone())
                .unwrap_or_else(|| wc.to_string()),
            source_file: ev.map(|e| e.source_file.to_string()),
            line: ev.map(|e| e.start_line),
            column: ev.map(|e| e.start_column),
        };
    }
    WitnessHop::Terminal {
        evidence_kind: TerminalKind::Synthetic,
        operation_id: None,
        callsite_id: None,
        display_text: format!("{} {}", fact.op(), fact.resource_kind()),
        source_file: None,
        line: None,
        column: None,
    }
}

/// Whether [`edge_to_hop`] yields a hop for `edge` — the witness BFS's walkability
/// test, answered without building the hop. `edge_to_hop` itself returns `None`
/// exactly when this is false.
fn edge_has_hop(edge: &SnapshotGraphEdge) -> bool {
    match edge {
        SnapshotGraphEdge::ObjectRunUnresolved { .. } => false,
        SnapshotGraphEdge::DirectCall { .. }
        | SnapshotGraphEdge::ObjectRunResolved { .. }
        | SnapshotGraphEdge::EventDispatch { .. }
        | SnapshotGraphEdge::VariableTypedCall { .. }
        | SnapshotGraphEdge::InterfaceDispatch { .. }
        | SnapshotGraphEdge::ImplicitTrigger { .. }
        | SnapshotGraphEdge::TableEvent { .. }
        | SnapshotGraphEdge::PlatformEvent { .. }
        | SnapshotGraphEdge::TestHandler { .. } => true,
    }
}

/// `edgeToHop` (witness.ts). object-run-unresolved → None (BFS cannot walk through).
fn edge_to_hop(edge: &SnapshotGraphEdge, idx: &FingerprintIndexes) -> Option<WitnessHop> {
    match edge {
        SnapshotGraphEdge::DirectCall {
            to, callsite_id, ..
        } => {
            let display = idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone());
            let cs = idx.callsite_by_id.get(callsite_id.as_str()).copied();
            Some(WitnessHop::Call {
                routine_id: to.clone(),
                routine_display: display,
                callee_display: cs.map(|c| c.callee_display.clone()).unwrap_or_default(),
                callsite_id: callsite_id.clone(),
                source_file: cs.map(|c| c.source_file.to_string()),
                line: cs.map(|c| c.start_line),
                column: cs.map(|c| c.start_column),
            })
        }
        SnapshotGraphEdge::ObjectRunResolved {
            to,
            callsite_id,
            target_object,
            fires,
            ..
        } => {
            let display = idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone());
            let cs = idx.callsite_by_id.get(callsite_id.as_str()).copied();
            Some(WitnessHop::ObjectRun {
                routine_id: to.clone(),
                routine_display: display,
                target_display: idx.stable_id_to_display.get(target_object).cloned(),
                resolved: true,
                callsite_id: Some(callsite_id.clone()),
                source_file: cs.map(|c| c.source_file.to_string()),
                line: cs.map(|c| c.start_line),
                column: cs.map(|c| c.start_column),
                fires: *fires,
            })
        }
        SnapshotGraphEdge::ObjectRunUnresolved { .. } => None,
        // F1: a record operation raising a platform table event is shown as
        // the dispatch of that event to its subscriber (the raiser stands in
        // for the publisher, which the platform is).
        SnapshotGraphEdge::EventDispatch { to, event_id, .. }
        | SnapshotGraphEdge::TableEvent { to, event_id, .. } => {
            let display = idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone());
            Some(WitnessHop::EventDispatch {
                routine_id: to.clone(),
                routine_display: display,
                event_id: event_id.clone(),
                event_display: idx
                    .event_display_by_id
                    .get(event_id)
                    .cloned()
                    .unwrap_or_else(|| event_id.clone()),
            })
        }
        // ENG-691: a builtin raising a platform codeunit's event (`UI Helper Triggers`'
        // `GetDefaultRoundingPrecision`, ...), or a page run raising the page's (ENG-837): the hop
        // names that event and keeps the call's site.
        SnapshotGraphEdge::PlatformEvent {
            to,
            event_id,
            callsite_id,
            fires,
            ..
        } => Some(WitnessHop::PlatformEvent {
            fires: *fires,
            routine_id: to.clone(),
            routine_display: idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone()),
            event_id: event_id.clone(),
            event_display: idx
                .event_display_by_id
                .get(event_id)
                .cloned()
                .unwrap_or_else(|| event_id.clone()),
            callsite_id: callsite_id.clone(),
        }),
        // ENG-691: the test runner runs the handler: its own hop, no event.
        SnapshotGraphEdge::TestHandler {
            to, operation_id, ..
        } => Some(WitnessHop::TestHandler {
            routine_id: to.clone(),
            routine_display: idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone()),
            operation_id: operation_id.clone(),
        }),
        SnapshotGraphEdge::VariableTypedCall {
            to,
            callsite_id,
            receiver_type,
            fires,
            ..
        } => {
            let display = idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone());
            let cs = idx.callsite_by_id.get(callsite_id.as_str()).copied();
            Some(WitnessHop::VariableTypedCall {
                routine_id: to.clone(),
                routine_display: display,
                receiver_type: receiver_type.clone(),
                callee_display: cs.map(|c| c.callee_display.clone()),
                callsite_id: callsite_id.clone(),
                source_file: cs.map(|c| c.source_file.to_string()),
                line: cs.map(|c| c.start_line),
                column: cs.map(|c| c.start_column),
                fires: *fires,
            })
        }
        SnapshotGraphEdge::InterfaceDispatch {
            to,
            callsite_id,
            interface_name,
            candidate_count,
            ..
        } => {
            let display = idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone());
            let cs = idx.callsite_by_id.get(callsite_id.as_str()).copied();
            Some(WitnessHop::InterfaceDispatch {
                routine_id: to.clone(),
                routine_display: display,
                interface_name: interface_name.clone(),
                candidate_count: *candidate_count,
                callee_display: cs.map(|c| c.callee_display.clone()),
                callsite_id: callsite_id.clone(),
                source_file: cs.map(|c| c.source_file.to_string()),
                line: cs.map(|c| c.start_line),
                column: cs.map(|c| c.start_column),
            })
        }
        SnapshotGraphEdge::ImplicitTrigger {
            to,
            operation_id,
            trigger_kind,
            fires,
            anchor,
            ..
        } => {
            let display = idx
                .routine_display_by_id
                .get(to)
                .cloned()
                .unwrap_or_else(|| to.clone());
            Some(WitnessHop::ImplicitTrigger {
                routine_id: to.clone(),
                routine_display: display,
                operation_id: operation_id.clone(),
                trigger_kind: trigger_kind.clone(),
                fires: *fires,
                source_file: anchor.as_ref().map(|a| a.source_unit_id.clone()),
                line: anchor.as_ref().map(|a| a.range.start_line),
                column: anchor.as_ref().map(|a| a.range.start_column),
            })
        }
    }
}

/// `factEquivalent` (witness.ts). resourceId compared ONLY when BOTH Some (asymmetric).
/// resourceArgSource compared via canonical JSON when both Some. An HTTP call's method compared
/// always. dispatch → objectType compared (undefined-tolerant).
fn fact_equivalent(a: &Fact, b: &Fact) -> bool {
    if a.op() != b.op() {
        return false;
    }
    if a.resource_kind() != b.resource_kind() {
        return false;
    }
    if let (Some(ra), Some(rb)) = (a.resource_id(), b.resource_id())
        && ra != rb
    {
        return false;
    }
    if http_method_of(a) != http_method_of(b) {
        return false;
    }
    if let (Some(sa), Some(sb)) = (a.resource_arg_source(), b.resource_arg_source())
        && value_source_json(sa) != value_source_json(sb)
    {
        return false;
    }
    let oa = dispatch_object_type(a);
    let ob = dispatch_object_type(b);
    let a_is_dispatch = matches!(a.extra(), Some(SnapCapabilityExtra::Dispatch { .. }));
    let b_is_dispatch = matches!(b.extra(), Some(SnapCapabilityExtra::Dispatch { .. }));
    if a_is_dispatch || b_is_dispatch {
        // TS reads extra?.objectType on both; non-dispatch → undefined. Compare both
        // (undefined-tolerant: only the dispatch variant carries objectType).
        if oa != ob {
            return false;
        }
    }
    true
}

fn http_method_of(f: &Fact) -> Option<&str> {
    match f.extra() {
        Some(SnapCapabilityExtra::Http { method, .. }) => Some(method),
        _ => None,
    }
}

fn dispatch_object_type(f: &Fact) -> Option<&str> {
    match f.extra() {
        Some(SnapCapabilityExtra::Dispatch { object_type, .. }) => Some(object_type.as_str()),
        _ => None,
    }
}

/// A raw producer: a direct fact whose temp state is parameter-dependent. Its
/// class at a caller comes from the producer solve, never from the fact (#69 D1).
/// Mirrors the cone's `capability_cone::is_producer` (the temp state alone), so
/// a fact the cone keeps out of every shared cone is never a BFS carrier.
fn is_pd_snap(d: &Fact) -> bool {
    matches!(
        fact_temp_state_of(d),
        Some(SnapTempState::ParameterDependent { .. })
    )
}

/// THE carrier predicate (#69 D3) of the witness: the carrier set
/// ([`CarrierCache`]) and the terminal both read it, so the two can never
/// drift apart. A carrier
/// of inherited fact `f` is an ORDINARY direct fact `d`: same temp class,
/// `fact_equivalent`, and not a raw producer. Producer-origin facts are
/// witnessed by [`enumerate_proofs`] instead; arena states are never BFS
/// carriers (a state's class holds only in its own routine's frame).
fn is_bfs_carrier(d: &Fact, f: &Fact) -> bool {
    !is_pd_snap(d)
        && is_known_temp_snap(d) == is_known_temp_snap(f)
        && fact_equivalent(d, f)
        // An ORDINARY fact keeps its resource, or its lack of one, at every
        // caller (only the producer solve binds one, and a producer is no
        // carrier), so a carrier names a resource exactly when the fact does.
        // `fact_equivalent`'s one-sided leniency made a resource-less fact the
        // witness of every same-op fact: an insert through a `RecordRef` would
        // be shown writing tables that only a dependency boundary below it
        // writes. #369, the other way round: a typed insert
        // was shown as the witness of an unresolved insert in dependency code
        // below it, and the two rows shared one path, terminal and `factId`.
        && f.resource_id().is_some() == d.resource_id().is_some()
}

/// What [`enumerate_proofs`] found.
#[derive(Default)]
struct ProofOutcome {
    /// Each: the edge sequence root → … → the producer's owner, and the
    /// producer's fact (an index into `capability_facts`).
    paths: Vec<(Vec<EdgeIx>, usize)>,
    truncated: bool,
    /// The state or depth limit cut the enumeration.
    incomplete: bool,
    diagnostics: Vec<(String, Option<String>)>,
    /// Partial paths popped (the count `MAX_STATES` limits; the perf guard
    /// reads it, #289).
    popped: usize,
}

/// [`ProofKey`] lives in its own module so its fields are opaque to the rest
/// of this file: the proof walk can reach a candidate key only as a
/// `ProofKey`, whose hashes the perf guard counts (#289).
mod proof_key {
    use super::BoundaryEnd;

    /// A candidate key of [`super::enumerate_proofs`]: the projected hops' JSON,
    /// each as its root's dense id ([`super::HopCache::json_id`]: equal ids exactly
    /// when the texts are equal, ENG-100), and the boundary identity. The walk hashes
    /// one per crossing or uncrossed proof, never per partial path (#289); tests
    /// count the hashes to hold that.
    #[derive(PartialEq, Eq)]
    pub(super) struct ProofKey(Vec<u32>, Option<BoundaryEnd>);

    impl ProofKey {
        pub(super) fn new(json_ids: Vec<u32>, boundary: Option<BoundaryEnd>) -> Self {
            ProofKey(json_ids, boundary)
        }
    }

    // Hand-written only to count calls in tests; it hashes exactly the fields
    // `Eq` compares, so it agrees with the derived `Eq`.
    impl std::hash::Hash for ProofKey {
        fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
            #[cfg(test)]
            PROOF_KEY_HASHES.with(|n| n.set(n.get() + 1));
            self.0.hash(h);
            self.1.hash(h);
        }
    }

    #[cfg(test)]
    thread_local! {
        pub(super) static PROOF_KEY_HASHES: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }
}
#[cfg(test)]
use proof_key::PROOF_KEY_HASHES;

#[cfg(test)]
thread_local! {
    /// How often [`HopCache::json_id`] read and hashed a hop's JSON text (its
    /// per-edge cell empty): at most once per distinct edge per cache (ENG-100).
    static HOP_TEXTS_INTERNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
use proof_key::ProofKey;

/// What [`seed_reach`] found from one state.
#[derive(Clone)]
struct SeedReach {
    /// The links to the nearest seed (first in link order at that distance),
    /// and the seed state.
    seed: Option<(Vec<EdgeIx>, StateIx)>,
    /// No seed within the bound, and a state at the bound has a callee left
    /// unvisited: a seed may lie beyond `MAX_DEPTH`.
    beyond: bool,
    /// The states visited (they count toward `MAX_STATES`).
    visited: usize,
    /// A state of a routine an uncrossed prefix can hold (the root's, or a
    /// primary routine's) was visited: a search that forbids a prefix's
    /// states may answer differently.
    touched_prefix_kind: bool,
}

/// #369: the nearest seed below arena state `start`, at most `max_d` links
/// away, never through a state in `forbidden`: breadth-first over STATES,
/// each visited once. A shortest link path is simple, so it is one the
/// partial-path walk of [`enumerate_proofs`] would also find (it forbids only
/// revisiting a state of its own path); a seed is reachable within the bound
/// exactly when such a path exists.
fn seed_reach(
    idx: &FingerprintIndexes,
    root: &str,
    start: StateIx,
    max_d: usize,
    forbidden: &std::collections::HashSet<StateIx>,
) -> SeedReach {
    let states = &idx.pd.states;
    let mut parent: HashMap<StateIx, Option<(StateIx, EdgeIx)>> = HashMap::new();
    parent.insert(start, None);
    let mut frontier = vec![start];
    let mut out = SeedReach {
        seed: None,
        beyond: false,
        visited: 0,
        touched_prefix_kind: false,
    };
    let mut d = 0usize;
    loop {
        for &s in &frontier {
            out.visited += 1;
            let st = &states[s];
            out.touched_prefix_kind |= st.routine == root || !idx.is_dependency(&st.routine);
            if st.seed {
                let mut edges = Vec::with_capacity(d);
                let mut cur = s;
                while let Some(Some((p, e))) = parent.get(&cur) {
                    edges.push(*e);
                    cur = *p;
                }
                edges.reverse();
                out.seed = Some((edges, s));
                return out;
            }
        }
        let unseen = |c: &StateIx, parent: &HashMap<StateIx, _>| {
            !parent.contains_key(c) && !forbidden.contains(c)
        };
        if d == max_d {
            out.beyond = frontier.iter().any(|&s| {
                idx.pd.links[states[s].links.clone()]
                    .iter()
                    .any(|(c, _)| unseen(c, &parent))
            });
            return out;
        }
        let mut next = Vec::new();
        for &s in &frontier {
            for &(c, e) in &idx.pd.links[states[s].links.clone()] {
                if unseen(&c, &parent) {
                    parent.insert(c, Some((s, e)));
                    next.push(c);
                }
            }
        }
        if next.is_empty() {
            return out;
        }
        frontier = next;
        d += 1;
    }
}

/// Depth-0 proofs (#69 D3) for inherited fact `f` at `root`: for every NON-seed
/// arena state of `root` whose producer fact is `fact_equivalent` to `f` and
/// whose class is `f`'s, every link path from that state down to the seed whose
/// FIRST edge is `f`'s first hop ([`is_first_hop`] over [`fact_first_hop`]: its
/// firing operation for a trigger-first fact, its event id for an event-first
/// fact, else its callsite; the witness's first-hop contract).
/// Each proof is a complete path from `root`, so it holds in `root`'s frame by
/// construction. Breadth-first by length; a path never revisits a STATE (it may
/// revisit a routine). Limits: `MAX_DEPTH` edges, `MAX_STATES` expansions.
///
/// The cap counts distinct CANDIDATES (spec §14.3.1 item 4 (c)): a proof's key
/// is the caller's, its projected path and end, and under rule B the path is
/// cut at its first edge into dependency code (§14.3.5 item 5), so many proofs
/// behind one boundary are one candidate. A partial path that crosses the
/// boundary at length `i` has its key fixed with projected length `i`, so all
/// that is left to ask is whether a seed lies below it: one breadth-first
/// search over states ([`seed_reach`]), answered at the crossing, before any
/// longer uncrossed path is walked (its "level" is `i`). #369: this was a walk
/// of every simple path below the crossing until one reached a seed, which is
/// exponential in the dependency code's depth; on a large workspace it spent
/// `MAX_STATES` before any proof, and rows lost their witness. Once `cap`
/// keys are found, the rest of that level is still enumerated: every candidate
/// left out is longer than all of those, so the capped result is a prefix of
/// the uncapped one in key order. Every distinct (edges, producer) proof found
/// is returned (equal keys are the caller's twins; a crossed key gives one,
/// through its nearest seed). Partial paths are parent-linked nodes, so a push
/// costs one node, never a copy of the path.
fn enumerate_proofs<'i>(
    root: &str,
    f: &Fact,
    idx: &'i FingerprintIndexes,
    cap: usize,
    hop_cache: &mut HopCache<'i>,
) -> ProofOutcome {
    /// An UNCROSSED partial path's last state and its parent node plus the
    /// edge between them (`None` at the root state).
    struct Node {
        state: StateIx,
        parent: Option<(usize, EdgeIx)>,
        len: usize,
    }
    let key_of =
        |n: &[Node], mut cur: usize, boundary: Option<BoundaryEnd>, hc: &mut HopCache<'i>| {
            // Each hop's JSON as its id (ENG-100), not a copy of the text.
            let mut json_ids = Vec::new();
            while let Some((parent, e)) = n[cur].parent {
                json_ids.push(hc.json_id(&idx.typed_edges[e], idx));
                cur = parent;
            }
            json_ids.reverse();
            ProofKey::new(json_ids, boundary)
        };
    let mut out = ProofOutcome::default();
    if fact_first_hop(f).is_none() {
        return out;
    }
    let Some(root_states) = idx.pd.by_routine.get(root) else {
        return out;
    };
    let kt = is_known_temp_snap(f);
    let mut nodes: Vec<Node> = root_states
        .iter()
        .filter(|&&s| {
            let st = &idx.pd.states[s];
            !st.seed
                && (st.temp_state == TempStateKind::Known(true)) == kt
                && fact_equivalent(&idx.capability_facts[st.producer_fact], f)
                // As `is_bfs_carrier`: a producer naming a resource never
                // witnesses a fact with none (an unresolved write was shown at
                // a typed producer's operation), nor the other way round.
                && idx.capability_facts[st.producer_fact].resource_id().is_some()
                    == f.resource_id().is_some()
        })
        .map(|&s| Node {
            state: s,
            parent: None,
            len: 0,
        })
        .collect();
    let mut queue: std::collections::VecDeque<usize> = (0..nodes.len()).collect();
    // `seed_reach` with nothing forbidden, by (state, bound): valid for every
    // prefix whose search touched no state a prefix can hold.
    let mut reach_memo: HashMap<(StateIx, usize), SeedReach> = HashMap::new();
    let no_states = std::collections::HashSet::new();
    // Only inserted into (never iterated), so its hasher cannot reach output
    // (ENG-105: SipHash here was ~2% of `alsem fingerprint`'s CPU).
    let mut seen: crate::fxhash::FxHashSet<(Vec<EdgeIx>, usize)> = Default::default();
    // Each distinct key once, as a dense id (its index in `key_ids`): a pop
    // tests `found[id]` and never hashes the key again (#289: hashing it per
    // pop cost ≈4× CPU). `IndexSet` keeps each entry's hash, so
    // growing it never rehashes a key. Fx, not SipHash (ENG-98: SipHash over
    // the keys' hop JSON was 17.9% of one `alsem fingerprint`'s CPU); an
    // `IndexSet` keeps insertion order whatever its hasher.
    let mut key_ids: indexmap::IndexSet<ProofKey, crate::fxhash::FxBuildHasher> =
        indexmap::IndexSet::default();
    let mut found: Vec<bool> = Vec::new();
    let mut found_count = 0usize;
    let mut intern = |key: ProofKey, found: &mut Vec<bool>| {
        let (id, new) = key_ids.insert_full(key);
        if new {
            found.push(false);
        }
        id
    };
    // The level at which the `cap`-th distinct candidate was found.
    let mut cut_len: Option<usize> = None;
    let mut popped = 0usize;
    let mut depth_exceeded = false;
    'walk: while let Some(&ni) = queue.front() {
        if cut_len.is_some_and(|cut| nodes[ni].len > cut) {
            break;
        }
        queue.pop_front();
        let len = nodes[ni].len;
        popped += 1;
        if popped > MAX_STATES {
            out.diagnostics.push((
                "state-limit-exceeded".to_string(),
                Some(format!("maxExpandedStates={MAX_STATES}")),
            ));
            out.incomplete = true;
            break;
        }
        if len > MAX_DEPTH {
            depth_exceeded = true;
            continue;
        }
        let st = &idx.pd.states[nodes[ni].state];
        if st.seed {
            let mut edges = Vec::with_capacity(len);
            let mut cur = ni;
            while let Some((parent, e)) = nodes[cur].parent {
                edges.push(e);
                cur = parent;
            }
            edges.reverse();
            if seen.insert((edges.clone(), st.producer_fact)) {
                out.paths.push((edges, st.producer_fact));
                let key = intern(key_of(&nodes, ni, None, hop_cache), &mut found);
                if !std::mem::replace(&mut found[key], true) {
                    found_count += 1;
                    if found_count >= cap {
                        cut_len.get_or_insert(len);
                    }
                }
            }
            continue;
        }
        for &(callee, e) in &idx.pd.links[st.links.clone()] {
            let edge = &idx.typed_edges[e];
            if len == 0 && !is_first_hop(edge, f) {
                continue;
            }
            let mut cur = Some(ni);
            let mut revisits = false;
            while let Some(c) = cur {
                if nodes[c].state == callee {
                    revisits = true;
                    break;
                }
                cur = nodes[c].parent.map(|(parent, _)| parent);
            }
            if revisits {
                continue;
            }
            if edge_to(edge).is_some_and(|to| idx.is_dependency(to)) {
                // The crossing fixes the key: is there a seed below it?
                let b = boundary_terminal(edge, idx).0;
                let key = intern(key_of(&nodes, ni, Some(b), hop_cache), &mut found);
                if found[key] {
                    continue;
                }
                // The callee sits at length `len + 1`; a path is kept up to
                // `MAX_DEPTH` links.
                let Some(max_d) = MAX_DEPTH.checked_sub(len + 1) else {
                    depth_exceeded = true;
                    continue;
                };
                let mut reach = reach_memo
                    .entry((callee, max_d))
                    .or_insert_with(|| seed_reach(idx, root, callee, max_d, &no_states))
                    .clone();
                if reach.touched_prefix_kind {
                    // The search may run through this prefix's own states,
                    // which a proof never revisits: search again without them.
                    let mut prefix = std::collections::HashSet::new();
                    let mut cur = Some(ni);
                    while let Some(c) = cur {
                        prefix.insert(nodes[c].state);
                        cur = nodes[c].parent.map(|(parent, _)| parent);
                    }
                    reach = seed_reach(idx, root, callee, max_d, &prefix);
                }
                popped += reach.visited;
                if popped > MAX_STATES {
                    out.diagnostics.push((
                        "state-limit-exceeded".to_string(),
                        Some(format!("maxExpandedStates={MAX_STATES}")),
                    ));
                    out.incomplete = true;
                    break 'walk;
                }
                match reach.seed {
                    Some((suffix, seed)) => {
                        let mut edges = Vec::with_capacity(len + 1 + suffix.len());
                        let mut cur = ni;
                        while let Some((parent, pe)) = nodes[cur].parent {
                            edges.push(pe);
                            cur = parent;
                        }
                        edges.reverse();
                        edges.push(e);
                        edges.extend(suffix);
                        let producer = idx.pd.states[seed].producer_fact;
                        if seen.insert((edges.clone(), producer)) {
                            out.paths.push((edges, producer));
                        }
                        found[key] = true;
                        found_count += 1;
                        if found_count >= cap {
                            cut_len.get_or_insert(len);
                        }
                    }
                    None => depth_exceeded |= reach.beyond,
                }
                continue;
            }
            nodes.push(Node {
                state: callee,
                parent: Some((ni, e)),
                len: len + 1,
            });
            queue.push_back(nodes.len() - 1);
        }
    }
    if cut_len.is_some() && !queue.is_empty() {
        out.truncated = true;
    }
    if depth_exceeded {
        out.diagnostics.push((
            "depth-exceeded".to_string(),
            Some(format!("maxDepth={MAX_DEPTH}")),
        ));
        out.incomplete = true;
    }
    out.popped = popped;
    out
}

/// One graph edge's witness hop and its projection, shared by every path
/// through that edge.
struct NodeMemo {
    hop: Rc<WitnessHop>,
    projected: Option<Rc<ProjHop>>,
    /// The projected hop's JSON as a dense id of its root's [`HopCache`] (equal ids
    /// iff equal JSON), set on first use by [`HopCache::json_id`] (ENG-100).
    json_id: std::cell::OnceCell<u32>,
}

/// [`NodeMemo`]s keyed by graph edge, kept across the witnesses of one root. A
/// hop and its projection depend only on the edge (see [`HopCache::get`]), and
/// one root's witnesses walk the same edges again and again — so each is built
/// once per root.
///
/// Keyed by the edge's index in `idx.typed_edges` ([`DenseMemos`]), or by its
/// address for any other edge. Both name the edge's address. `'i` ties the cache
/// to the borrow of the graph that owns the edges, so it cannot outlive them: a
/// freed edge's address, reused by another edge, can never hit a stale memo.
///
/// The slot table (a slot per edge of the whole slice) is the thread's: a cache
/// takes it on first use, and on drop empties the slots it filled and hands it
/// back (ENG-106). A fresh zeroed table per root cost the allocator's page
/// set-up and purge per root, on every worker's heap (`purge_delay` is 0).
#[derive(Default)]
pub struct HopCache<'i>(
    /// Memos of edges outside the [`DenseMemos`] slice, by address.
    HashMap<*const SnapshotGraphEdge, Rc<NodeMemo>>,
    std::marker::PhantomData<&'i SnapshotGraphEdge>,
    /// Each distinct projected hop JSON's dense id ([`HopCache::json_id`]).
    crate::fxhash::FxHashMap<String, u32>,
    /// ENG-105: memos by the edge's index in one `typed_edges` slice (the first
    /// one asked about, its start address and length kept), no hashing. Every
    /// walked edge lives there; the address map above serves any other edge.
    DenseMemos,
);

/// [`HopCache`]'s memo slots by edge index, for one slice of edges.
#[derive(Default)]
struct DenseMemos {
    base: usize,
    len: usize,
    /// At least `len` slots once taken; only the `filled` ones hold a memo.
    slots: Vec<Option<Rc<NodeMemo>>>,
    filled: Vec<u32>,
}

thread_local! {
    /// The thread's spare slot table, every slot empty (ENG-106).
    static SPARE_SLOTS: std::cell::RefCell<Vec<Option<Rc<NodeMemo>>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

impl DenseMemos {
    /// `edge`'s index in `edges` when this cache's slots are for `edges` (taken
    /// for them on first use) and `edge` is one of them.
    fn index_of(&mut self, edge: &SnapshotGraphEdge, edges: &[SnapshotGraphEdge]) -> Option<usize> {
        let base = edges.as_ptr() as usize;
        if self.len == 0 && !edges.is_empty() {
            self.base = base;
            self.len = edges.len();
            self.slots = SPARE_SLOTS.with(|s| std::mem::take(&mut *s.borrow_mut()));
            if self.slots.len() < edges.len() {
                self.slots.resize(edges.len(), None);
            }
        }
        if self.base != base || self.len != edges.len() {
            return None;
        }
        let size = std::mem::size_of::<SnapshotGraphEdge>();
        let offset = (edge as *const SnapshotGraphEdge as usize).checked_sub(base)?;
        let i = offset / size;
        (offset % size == 0 && i < self.len && std::ptr::eq(&edges[i], edge)).then_some(i)
    }

    /// Slot `i`'s memo, built by `build` on first use.
    fn slot(&mut self, i: usize, build: impl FnOnce() -> NodeMemo) -> Rc<NodeMemo> {
        let slot = &mut self.slots[i];
        if slot.is_none() {
            self.filled
                .push(u32::try_from(i).expect("edge index fits u32"));
        }
        Rc::clone(slot.get_or_insert_with(|| Rc::new(build())))
    }
}

impl Drop for DenseMemos {
    /// Empties the filled slots and gives the table back to the thread (a
    /// larger spare is kept).
    fn drop(&mut self) {
        for &i in &self.filled {
            self.slots[i as usize] = None;
        }
        let slots = std::mem::take(&mut self.slots);
        let _ = SPARE_SLOTS.try_with(|s| {
            let mut spare = s.borrow_mut();
            if slots.len() > spare.len() {
                *spare = slots;
            }
        });
    }
}

/// `edge`'s memo: its hop and projection, built from the edge alone.
fn build_memo(edge: &SnapshotGraphEdge, idx: &FingerprintIndexes) -> NodeMemo {
    let hop = edge_to_hop(edge, idx).expect("only edges with a hop are walked (edge_has_hop)");
    let from_id = edge_from(edge);
    let from_display = idx
        .routine_display_by_id
        .get(from_id)
        .cloned()
        .unwrap_or_else(|| from_id.to_string());
    let projected = project_hop(&hop, from_id, &from_display, idx).map(ProjHop::new);
    NodeMemo {
        hop: Rc::new(hop),
        projected,
        json_id: std::cell::OnceCell::new(),
    }
}

impl<'i> HopCache<'i> {
    /// The memo of `edge`, built on first use. A hop leaves the routine its
    /// edge leaves, so the hop and its projection are a function of the edge
    /// alone — what makes keying by edge sound.
    fn get(&mut self, edge: &'i SnapshotGraphEdge, idx: &FingerprintIndexes) -> Rc<NodeMemo> {
        if let Some(i) = self.3.index_of(edge, idx.typed_edges) {
            return self.3.slot(i, || build_memo(edge, idx));
        }
        Rc::clone(
            self.0
                .entry(edge as *const SnapshotGraphEdge)
                .or_insert_with(|| Rc::new(build_memo(edge, idx))),
        )
    }

    /// `edge`'s projected hop JSON as a dense id: equal ids exactly when the JSON
    /// texts are equal, within this cache (one root). The text is hashed once per
    /// edge, here, so a proof key of ids never re-reads it (ENG-100: interning keys
    /// of whole JSON texts cost 14.8% of one `alsem fingerprint`'s CPU).
    fn json_id(&mut self, edge: &'i SnapshotGraphEdge, idx: &FingerprintIndexes) -> u32 {
        let memo = self.get(edge, idx);
        if let Some(&id) = memo.json_id.get() {
            return id;
        }
        #[cfg(test)]
        HOP_TEXTS_INTERNED.with(|n| n.set(n.get() + 1));
        let json = memo
            .projected
            .as_ref()
            .expect("a walked edge projects")
            .json();
        let next = u32::try_from(self.2.len()).expect("fewer than 2^32 hop texts");
        let id = *self.2.entry(json.to_string()).or_insert(next);
        let _ = memo.json_id.set(id);
        id
    }
}

/// Every field of an inherited fact that [`is_bfs_carrier`] reads from it: the
/// `(op, resource_kind)` bucket, the temp class, and what `fact_equivalent(d,
/// fact)` reads from `fact` (resource id, the `resourceArgSource` JSON it
/// compares, the HTTP method, and the dispatch object type, present exactly when the fact is a
/// dispatch). Two facts with equal keys have the same carriers.
#[derive(Clone, PartialEq, Eq, Hash)]
struct CarrierKey {
    op: String,
    resource_kind: String,
    resource_id: Option<String>,
    resource_arg_source_json: Option<String>,
    http_method: Option<String>,
    dispatch_object_type: Option<String>,
    known_temp: bool,
}

impl CarrierKey {
    fn of(fact: &Fact) -> CarrierKey {
        CarrierKey {
            op: fact.op().to_string(),
            resource_kind: fact.resource_kind().to_string(),
            resource_id: fact.resource_id().map(str::to_string),
            resource_arg_source_json: fact.resource_arg_source().map(value_source_json),
            http_method: http_method_of(fact).map(str::to_string),
            dispatch_object_type: dispatch_object_type(fact).map(str::to_string),
            known_temp: is_known_temp_snap(fact),
        }
    }
}

/// The routines that carry a fact (its [`CarrierKey`]), shared by every root's
/// witnesses (a root's inherited facts mostly repeat across the roots above
/// them). A miss builds outside the lock; two threads racing on one key build
/// the same set, and the first insert wins.
#[derive(Default)]
pub struct CarrierCache<'i>(
    std::sync::Mutex<HashMap<CarrierKey, std::sync::Arc<std::collections::HashSet<&'i str>>>>,
    /// Per carrier key, every routine that may reach a carrier: the carriers
    /// and their callers, transitively, over every typed edge
    /// ([`CarrierCache::reaching`]).
    std::sync::Mutex<HashMap<CarrierKey, std::sync::Arc<std::collections::HashSet<&'i str>>>>,
    /// Per `include_reads`, every routine that may reach ANY effect
    /// ([`CarrierCache::reaching_any`]).
    std::sync::Mutex<HashMap<bool, std::sync::Arc<std::collections::HashSet<&'i str>>>>,
    /// Per carrier key, [`CarrierCache::reaching_unchosen`].
    std::sync::Mutex<HashMap<CarrierKey, std::sync::Arc<std::collections::HashSet<&'i str>>>>,
);

impl<'i> CarrierCache<'i> {
    /// ENG-1303: as [`Self::reaching`], for the carriers whose HTTP call has a method that no
    /// parameter chooses: a routine that isn't in the set reaches calls with a chosen method only.
    fn reaching_unchosen(
        &self,
        fact: &Fact,
        idx: &'i FingerprintIndexes,
    ) -> std::sync::Arc<std::collections::HashSet<&'i str>> {
        let key = CarrierKey::of(fact);
        if let Some(set) = self.3.lock().expect("carrier cache lock").get(&key) {
            return std::sync::Arc::clone(set);
        }
        let carriers = self.of(fact, idx);
        let unchosen = carriers.iter().copied().filter(|c| {
            let facts = idx.direct_facts_by_routine.get(*c).into_iter().flatten();
            facts
                .filter(|d| is_bfs_carrier(d, fact))
                .any(|d| idx.sends("", d).is_none())
        });
        let seen = std::sync::Arc::new(callers_closure(unchosen, idx));
        let mut sets = self.3.lock().expect("carrier cache lock");
        std::sync::Arc::clone(sets.entry(key).or_insert(seen))
    }

    /// The carriers of `fact`: the subjects of the ordinary direct facts that
    /// [`is_bfs_carrier`] accepts. `fact_equivalent` requires `op` and
    /// `resource_kind` equal, so only that bucket can hold one.
    fn of(
        &self,
        fact: &Fact,
        idx: &'i FingerprintIndexes,
    ) -> std::sync::Arc<std::collections::HashSet<&'i str>> {
        let key = CarrierKey::of(fact);
        if let Some(set) = self.0.lock().expect("carrier cache lock").get(&key) {
            return std::sync::Arc::clone(set);
        }
        let set: std::collections::HashSet<&'i str> = idx
            .direct_facts_by_op_kind
            .get(&(fact.op().to_string(), fact.resource_kind().to_string()))
            .into_iter()
            .flatten()
            .filter(|d| is_bfs_carrier(d, fact))
            .map(|d| d.subject())
            .collect();
        std::sync::Arc::clone(
            self.0
                .lock()
                .expect("carrier cache lock")
                .entry(key)
                .or_insert(std::sync::Arc::new(set)),
        )
    }

    /// Every routine from which a carrier of `fact` may be reached: the
    /// carriers and, transitively, the callers of each (`incoming_edges`,
    /// every typed edge, so a superset of what a witness can walk). A routine
    /// outside it reaches no carrier, so the site search
    /// ([`reconstruct_site_witnesses`]) never enters it. One reverse search
    /// per carrier key, shared by every root.
    fn reaching(
        &self,
        fact: &Fact,
        idx: &'i FingerprintIndexes,
    ) -> std::sync::Arc<std::collections::HashSet<&'i str>> {
        let key = CarrierKey::of(fact);
        if let Some(set) = self.1.lock().expect("carrier cache lock").get(&key) {
            return std::sync::Arc::clone(set);
        }
        let carriers = self.of(fact, idx);
        let seen = callers_closure(carriers.iter().copied(), idx);
        std::sync::Arc::clone(
            self.1
                .lock()
                .expect("carrier cache lock")
                .entry(key)
                .or_insert(std::sync::Arc::new(seen)),
        )
    }

    /// Every routine from which a direct fact of ANY effect type may be
    /// reached (table reads only with `include_reads`): the entry-point check
    /// of [`digest_one_root`] enters only these. Shared by every root.
    fn reaching_any(
        &self,
        idx: &'i FingerprintIndexes,
        include_reads: bool,
    ) -> std::sync::Arc<std::collections::HashSet<&'i str>> {
        if let Some(set) = self
            .2
            .lock()
            .expect("carrier cache lock")
            .get(&include_reads)
        {
            return std::sync::Arc::clone(set);
        }
        let owners = idx
            .direct_facts_by_routine
            .iter()
            .filter(|(_, facts)| {
                facts.iter().any(|f| {
                    is_effect_fact(f)
                        || (include_reads && f.op() == "read" && f.resource_kind() == "table")
                })
            })
            .map(|(r, _)| r.as_str());
        let seen = callers_closure(owners, idx);
        std::sync::Arc::clone(
            self.2
                .lock()
                .expect("carrier cache lock")
                .entry(include_reads)
                .or_insert(std::sync::Arc::new(seen)),
        )
    }
}

/// Whether direct fact `f` is a digest effect (`digest_one_root`'s filter):
/// it has an effect type and is no object-run dispatch.
fn is_effect_fact(f: &Fact) -> bool {
    !(f.op() == "execute" && matches!(f.extra(), Some(SnapCapabilityExtra::Dispatch { .. })))
        && effect_type_of(f).is_some()
}

/// `start` and, transitively, every caller of each (`incoming_edges`).
fn callers_closure<'i>(
    start: impl Iterator<Item = &'i str>,
    idx: &'i FingerprintIndexes,
) -> std::collections::HashSet<&'i str> {
    let mut seen: std::collections::HashSet<&'i str> = start.collect();
    let mut queue: Vec<&'i str> = seen.iter().copied().collect();
    while let Some(v) = queue.pop() {
        for u in idx.incoming_edges.get(v).into_iter().flatten() {
            if seen.insert(u.as_str()) {
                queue.push(u.as_str());
            }
        }
    }
    seen
}

// Test hook (W3, W8): the DAGs built on this thread.
#[cfg(test)]
thread_local! {
    pub(crate) static DAG_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The graph of every shortest path from one first hop of one root (spec
/// §14.3.1 items 1-3): breadth-first search from a virtual source joined to
/// every seed (CLRS, *Introduction to Algorithms*, 3rd ed., §22.2), keeping
/// EVERY predecessor at distance `δ − 1` instead of CLRS's one. BFS gives the
/// true distances (Theorem 22.5), and an edge `(u, v)` lies on a shortest path
/// to `v` exactly when `δ(v) = δ(u) + 1`, so the source-to-`v` paths of this
/// predecessor DAG are exactly the shortest paths to `v`. Shortest paths are
/// simple, so no per-path visited set is needed. The DAG depends only on (root,
/// first hop), never on the fact.
///
/// ENG-117: its maps and `Marking`'s use FxHash. `info` is iterated three
/// times, none in an order that reaches output (a BTreeMap fill, a sum, an
/// `any`); the rest are only looked up.
struct WitDag<'i> {
    /// Each reached routine's `δ` and its predecessors.
    info: FxHashMap<&'i str, (usize, Preds<'i>)>,
    /// The first-hop edges that carry a hop, sorted by target routine
    /// (stable): the trie root's children.
    seeds: Vec<(&'i str, &'i SnapshotGraphEdge)>,
    /// Opaque call-site and op seeds (A1-19: no out-edge, no direct fact,
    /// coverage `unknown`): accepting states of length 1 for EVERY fact of the
    /// root (A4-01). An event first hop has none.
    opaque: FxHashSet<&'i str>,
    /// The routines at `MAX_DEPTH` with an out-edge, left unexpanded (item 6).
    depth_frontier: FxHashSet<&'i str>,
    /// Per-fact markings, by the sorted carriers at `dmin` (A2-09): facts that
    /// share their nearest carriers share one.
    markings: std::cell::RefCell<FxHashMap<Vec<&'i str>, Rc<Marking<'i>>>>,
    /// Item 6's answer per carrier set (sorted): is a carrier behind the depth
    /// frontier? Asked only by facts with no path.
    behind_frontier: std::cell::RefCell<FxHashMap<Vec<&'i str>, bool>>,
}

/// A routine's DAG predecessors `(u, e)`, every one with `δ(u) = δ − 1`
/// (`u = None` for a seed), appended in BFS order.
type Preds<'i> = Vec<(Option<&'i str>, &'i SnapshotGraphEdge)>;

/// The shortest-path sub-DAG that ends at one set of carriers at `dmin`, each
/// marked routine with the bit set of candidate lengths reachable from it
/// (spec §14.3.1 item 4 (a)). On the cut (rule B off) every routine is primary
/// and the carriers are the only accepting states it marks, so every set is
/// `{dmin}`; the opaque seeds' length 1 lives on the DAG.
///
/// Under rule B (spec §14.3.5 item 1) a dependency routine ends a path: it is
/// marked (the pass walks through it to reach the primary code above it) but
/// carries no bits, and a marked edge `u → b` from a primary `u` into a
/// dependency `b` is a boundary candidate of length `δ(u)` (`None` = the root,
/// length 0).
struct Marking<'i> {
    /// Every marked routine; a dependency routine's bits are 0.
    bits: FxHashMap<&'i str, u128>,
    /// The PRIMARY carriers at `dmin`: a path's `carrier` ends.
    carriers: FxHashSet<&'i str>,
    /// Marked boundary edges, by the primary routine they leave.
    boundary: FxHashMap<Option<&'i str>, Vec<&'i SnapshotGraphEdge>>,
}

impl<'i> WitDag<'i> {
    fn build(
        root_id: &str,
        first_hop: FirstHop,
        seeds: Vec<(&'i str, &'i SnapshotGraphEdge)>,
        idx: &'i FingerprintIndexes,
    ) -> WitDag<'i> {
        let mut info: FxHashMap<&'i str, (usize, Preds<'i>)> = FxHashMap::default();
        let mut depth_frontier = FxHashSet::default();
        let mut queue: std::collections::VecDeque<&'i str> = std::collections::VecDeque::new();
        for &(to, e) in &seeds {
            match info.get_mut(to) {
                Some((_, preds)) => preds.push((None, e)),
                None => {
                    info.insert(to, (1, vec![(None, e)]));
                    queue.push_back(to);
                }
            }
        }
        while let Some(u) = queue.pop_front() {
            let d = info[u].0;
            let outs = idx.outgoing_edges.get(u).map_or(&[][..], Vec::as_slice);
            if d >= MAX_DEPTH {
                if !outs.is_empty() {
                    depth_frontier.insert(u);
                }
                continue;
            }
            for &e in outs {
                let Some(v) = edge_to(e).filter(|&v| v != root_id && edge_has_hop(e)) else {
                    continue;
                };
                match info.get_mut(v) {
                    Some((dv, preds)) if *dv == d + 1 => preds.push((Some(u), e)),
                    Some(_) => {}
                    None => {
                        info.insert(v, (d + 1, vec![(Some(u), e)]));
                        queue.push_back(v);
                    }
                }
            }
        }
        let opaque = if matches!(first_hop, FirstHop::Event(_) | FirstHop::OpEvent(..)) {
            FxHashSet::default()
        } else {
            seeds
                .iter()
                .map(|&(to, _)| to)
                .filter(|to| {
                    idx.outgoing_edges.get(*to).is_none_or(Vec::is_empty)
                        && idx
                            .direct_facts_by_routine
                            .get(*to)
                            .is_none_or(Vec::is_empty)
                        && idx
                            .coverage_by_routine
                            .get(*to)
                            .is_some_and(|c| c.direct_status == "unknown")
                })
                .collect()
        };
        WitDag {
            info,
            seeds,
            opaque,
            depth_frontier,
            markings: std::cell::RefCell::new(FxHashMap::default()),
            behind_frontier: std::cell::RefCell::new(FxHashMap::default()),
        }
    }

    /// The site search's DAG ([`reconstruct_site_witnesses`]): every shortest
    /// path from `root_id` over ALL its first hops (`seeds`), entering only
    /// routines in `keep` (those that may reach a carrier). Under rule B a
    /// dependency routine is a leaf: a path ends on entering dependency code.
    /// No opaque seeds (they carry no site). `depth_frontier` holds the kept
    /// routines at `MAX_DEPTH` with a kept callee left unexpanded: a site may
    /// lie beyond them.
    fn build_reach(
        root_id: &str,
        seeds: Vec<(&'i str, &'i SnapshotGraphEdge)>,
        idx: &'i FingerprintIndexes,
        keep: &std::collections::HashSet<&'i str>,
    ) -> WitDag<'i> {
        let mut info: FxHashMap<&'i str, (usize, Preds<'i>)> = FxHashMap::default();
        let mut depth_frontier = FxHashSet::default();
        let mut queue: std::collections::VecDeque<&'i str> = std::collections::VecDeque::new();
        let seeds: Vec<(&'i str, &'i SnapshotGraphEdge)> = seeds
            .into_iter()
            .filter(|(to, _)| keep.contains(to))
            .collect();
        for &(to, e) in &seeds {
            match info.get_mut(to) {
                Some((_, preds)) => preds.push((None, e)),
                None => {
                    info.insert(to, (1, vec![(None, e)]));
                    queue.push_back(to);
                }
            }
        }
        while let Some(u) = queue.pop_front() {
            if idx.is_dependency(u) {
                continue;
            }
            let d = info[u].0;
            let outs = idx.outgoing_edges.get(u).map_or(&[][..], Vec::as_slice);
            let kept = |e: &SnapshotGraphEdge| {
                edge_to(e).is_some_and(|v| v != root_id && edge_has_hop(e) && keep.contains(v))
            };
            if d >= MAX_DEPTH {
                if outs.iter().any(|e| kept(e)) {
                    depth_frontier.insert(u);
                }
                continue;
            }
            for &e in outs.iter().filter(|e| kept(e)) {
                let v = edge_to(e).expect("a kept edge has a target");
                match info.get_mut(v) {
                    Some((dv, preds)) if *dv == d + 1 => preds.push((Some(u), e)),
                    Some(_) => {}
                    None => {
                        info.insert(v, (d + 1, vec![(Some(u), e)]));
                        queue.push_back(v);
                    }
                }
            }
        }
        WitDag {
            info,
            seeds,
            opaque: FxHashSet::default(),
            depth_frontier,
            markings: std::cell::RefCell::new(FxHashMap::default()),
            behind_frontier: std::cell::RefCell::new(FxHashMap::default()),
        }
    }

    /// The marking of the carriers `at_min` (sorted), all at `dmin`: one
    /// backward pass over the predecessor lists, level by level (every
    /// predecessor is one level up), so a routine's bits are complete before
    /// they propagate. Bits propagate over primary routines only.
    fn marking(
        &self,
        at_min: &[&'i str],
        dmin: usize,
        idx: &FingerprintIndexes,
    ) -> Rc<Marking<'i>> {
        if let Some(m) = self.markings.borrow().get(at_min) {
            return Rc::clone(m);
        }
        let mut bits: FxHashMap<&'i str, u128> = FxHashMap::default();
        let mut carriers = FxHashSet::default();
        for &c in at_min {
            let primary = !idx.is_dependency(c);
            bits.insert(c, if primary { 1u128 << dmin } else { 0 });
            if primary {
                carriers.insert(c);
            }
        }
        let mut boundary: FxHashMap<Option<&'i str>, Vec<&'i SnapshotGraphEdge>> =
            FxHashMap::default();
        let mut level: Vec<&'i str> = at_min.to_vec();
        while !level.is_empty() {
            let mut next = Vec::new();
            for w in level {
                let (bw, w_dep) = (bits[w], idx.is_dependency(w));
                for &(u, e) in &self.info[w].1 {
                    let Some(u) = u else {
                        // The first hop itself enters dependency code.
                        if w_dep {
                            boundary.entry(None).or_default().push(e);
                        }
                        continue;
                    };
                    if !bits.contains_key(u) {
                        next.push(u);
                    }
                    let bu = bits.entry(u).or_insert(0);
                    if idx.is_dependency(u) {
                        continue;
                    }
                    if w_dep {
                        *bu |= 1u128 << self.info[u].0;
                        boundary.entry(Some(u)).or_default().push(e);
                    } else {
                        *bu |= bw;
                    }
                }
            }
            level = next;
        }
        let m = Rc::new(Marking {
            bits,
            carriers,
            boundary,
        });
        self.markings
            .borrow_mut()
            .insert(at_min.to_vec(), Rc::clone(&m));
        m
    }
}

/// One root's DAGs by first hop (spec §14.3.1 item 3), beside its
/// [`HopCache`]. Digest and the fingerprint query own one per root.
#[derive(Default)]
pub struct DagCache<'i>(HashMap<(u8, String), Rc<WitDag<'i>>>);

impl<'i> DagCache<'i> {
    /// The DAG of `(root_id, first_hop)`, built on first use from
    /// `first_edges` (the root's edges for that first hop).
    fn get(
        &mut self,
        root_id: &str,
        first_hop: FirstHop,
        first_edges: &[&'i SnapshotGraphEdge],
        idx: &'i FingerprintIndexes,
    ) -> Rc<WitDag<'i>> {
        let kind = match first_hop {
            FirstHop::Op(_) => 0,
            FirstHop::Event(_) => 1,
            FirstHop::Callsite(_) => 2,
            FirstHop::OpEvent(..) => 3,
        };
        let dag = self.0.entry((kind, first_hop.id())).or_insert_with(|| {
            let mut seeds: Vec<(&'i str, &'i SnapshotGraphEdge)> = first_edges
                .iter()
                .filter(|e| edge_has_hop(e))
                .filter_map(|&e| edge_to(e).map(|to| (to, e)))
                .collect();
            // By routine, stable (witness.ts:276's `?-1:1` comparator keeps
            // equal keys in insertion order under V8, as `.cmp` does here).
            seeds.sort_by(|a, b| a.0.cmp(b.0));
            let dag = WitDag::build(root_id, first_hop, seeds, idx);
            #[cfg(test)]
            {
                DAG_BUILDS.with(|c| c.set(c.get() + 1));
            }
            use crate::engine::l5::detector_context::cones_census as census;
            census::add_gated(&census::WITNESS_DAGS, 1);
            census::add_gated(&census::WITNESS_DAG_NODES, dag.info.len() as u64);
            census::add_gated(
                &census::WITNESS_DAG_PREDS,
                dag.info.values().map(|(_, p)| p.len() as u64).sum(),
            );
            Rc::new(dag)
        });
        Rc::clone(dag)
    }
}

/// A candidate's end key (spec §14.3.1 item 4), in key order: a rule-B
/// boundary (by its identity), a carrier, an opaque seed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum EndKey {
    Boundary(Rc<BoundaryEnd>),
    Carrier,
    Opaque,
}

/// The display of dependency routine `to` as a boundary names it.
/// MCP output plan 1d (B2): the owner-qualified name (`Codeunit
/// Reminder-Issue::OnRun`, as `query` prints a routine), so two `OnRun`s of
/// one app no longer read alike; `<App>.<Routine>` only when the owner's
/// identity is not in the snapshot.
fn boundary_display(to: &str, idx: &FingerprintIndexes) -> String {
    let app = idx
        .boundary
        .and_then(|b| b.dependency_app.get(to))
        .map_or("", |a| &**a);
    let routine = idx.routine_display_by_id.get(to).map_or(to, String::as_str);
    let owner = to.split_once(ROUTINE_ID_SEPARATOR).and_then(|(object, _)| {
        let kind = object.split(':').nth(1)?;
        let name = idx.stable_id_to_display.get(object)?;
        (!name.is_empty()).then(|| format!("{kind} {name}"))
    });
    match owner {
        Some(owner) => format!("{owner}::{routine}"),
        None => format!("{app}.{routine}"),
    }
}

/// Rule B's boundary of edge `e` (spec §14.3.5 item 2), from a primary
/// routine into the dependency routine `to`: its identity and its terminal
/// hop, `enters <App>.<Routine>` at the call site (a call), else the firing
/// operation (an implicit trigger), else the publish site (an event dispatch).
fn boundary_terminal(e: &SnapshotGraphEdge, idx: &FingerprintIndexes) -> (BoundaryEnd, WitnessHop) {
    let to = edge_to(e).expect("a boundary edge has a hop, so a target");
    let mut display = boundary_display(to, idx);
    let at = |a: &crate::engine::l5::snapshot::SnapshotSourceAnchor| {
        (
            Some(a.source_unit_id.clone()),
            Some(a.range.start_line),
            Some(a.range.start_column),
        )
    };
    let (id, evidence_kind, operation_id, callsite_id, (source_file, line, column)) = match e {
        // F1: a table event's terminal is its raising operation, as a
        // trigger's is.
        SnapshotGraphEdge::ImplicitTrigger {
            operation_id,
            anchor,
            ..
        }
        | SnapshotGraphEdge::TableEvent {
            operation_id,
            anchor,
            ..
        } => {
            let src = match idx.operation_by_id.get(operation_id.as_str()) {
                Some(ev) => (
                    Some(ev.source_file.to_string()),
                    Some(ev.start_line),
                    Some(ev.start_column),
                ),
                None => anchor.as_ref().map_or((None, None, None), at),
            };
            (
                format!("op:{operation_id}"),
                TerminalKind::Operation,
                Some(operation_id.clone()),
                None,
                src,
            )
        }
        SnapshotGraphEdge::EventDispatch {
            event_id,
            publish_anchor,
            ..
        } => (
            format!("ev:{event_id}"),
            TerminalKind::Synthetic,
            None,
            None,
            at(publish_anchor),
        ),
        // ENG-691: a platform event's terminal is its raising call's site: a call site, or for a
        // record operation's `SetFilter` (keyed by the operation's id) that operation.
        SnapshotGraphEdge::PlatformEvent { callsite_id, .. } => {
            let id = callsite_id.as_str();
            let src = idx
                .callsite_by_id
                .get(id)
                .map(|ev| (ev.source_file.to_string(), ev.start_line, ev.start_column))
                .or_else(|| {
                    idx.operation_by_id
                        .get(id)
                        .map(|ev| (ev.source_file.to_string(), ev.start_line, ev.start_column))
                })
                .map_or((None, None, None), |(f, l, c)| (Some(f), Some(l), Some(c)));
            (
                format!("cs:{callsite_id}"),
                TerminalKind::Callsite,
                None,
                Some(callsite_id.clone()),
                src,
            )
        }
        // ENG-691: a test's handler has no call site and no operation of its own; its
        // synthetic site is the identity (no anchor).
        SnapshotGraphEdge::TestHandler { operation_id, .. } => (
            format!("op:{operation_id}"),
            TerminalKind::Synthetic,
            None,
            None,
            (None, None, None),
        ),
        _ => {
            let cs = edge_callsite_id(e).expect("a call-family edge has a call site");
            let src = match idx.callsite_by_id.get(cs) {
                Some(ev) => (
                    Some(ev.source_file.to_string()),
                    Some(ev.start_line),
                    Some(ev.start_column),
                ),
                None => (None, None, None),
            };
            (
                format!("cs:{cs}"),
                TerminalKind::Callsite,
                None,
                Some(cs.to_string()),
                src,
            )
        }
    };
    if let Some(all) = idx.boundary_displays.get(&id) {
        display.clone_from(all);
    }
    let display_text = format!("enters {display}");
    (
        BoundaryEnd { id, display },
        WitnessHop::Terminal {
            evidence_kind,
            operation_id,
            callsite_id,
            display_text,
            source_file,
            line,
            column,
        },
    )
}

/// One witness candidate: its key (projected path, end key) and the raw path
/// it was read from (the terminal last; none for an opaque seed).
struct Candidate<'i> {
    projected: ProjPath,
    end: EndKey,
    path: WitnessPath,
    /// The routine an opaque candidate ends at.
    opaque_end: Option<&'i str>,
}

impl Candidate<'_> {
    fn key_cmp(&self, other: &Candidate) -> std::cmp::Ordering {
        self.projected
            .key_cmp(&other.projected)
            .then(self.end.cmp(&other.end))
    }
}

/// One trie node of [`TrieWalk`]: the routine its prefix ends at, the
/// equal-JSON edges into it (the first is the representative), and its parent
/// slot.
type TrieNode<'i> = (&'i str, Vec<&'i SnapshotGraphEdge>, usize);

/// The trie walk of spec §14.3.1 item 4 (b) over one fact's marking: one
/// depth-first walk per candidate length over the trie of PROJECTED PREFIXES,
/// whose children are a node's DAG out-edges into a marked routine whose bit
/// set holds the length, grouped by projected hop JSON, in JSON order. A hop's
/// JSON carries its `toRoutineId`, so equal-JSON alternatives are parallel
/// edges into ONE routine: a trie node's frontier is a single routine, and the
/// group is one child. Each distinct candidate is produced once, in key order;
/// the group's other edges are kept, because their hops can differ in
/// conditionality where JSON does not show it (a trigger's operation and
/// `fires`).
struct TrieWalk<'w, 'i> {
    root_id: &'w str,
    idx: &'i FingerprintIndexes<'i>,
    dag: &'w WitDag<'i>,
    marking: &'w Marking<'i>,
    hop_cache: &'w mut HopCache<'i>,
    /// The trie nodes. Slot 0 is the root, the empty prefix.
    arena: Vec<TrieNode<'i>>,
    /// The candidates found, in key order: (arena slot, end key, the boundary
    /// edge of a boundary end).
    found: Vec<Found<'i>>,
    /// The CALLER's `cap + 1` (A1-04).
    limit: usize,
    /// The fact's `dmin` (`None`: no carrier reached).
    dmin: Option<usize>,
}

/// One candidate of [`TrieWalk`]: arena slot, end key, boundary edge.
type Found<'i> = (usize, EndKey, Option<&'i SnapshotGraphEdge>);

impl<'i> TrieWalk<'_, 'i> {
    /// The candidates of length `l` below trie node `n`, at depth `k`.
    fn descend(&mut self, l: usize, k: usize, n: usize) {
        let routine = self.arena[n].0;
        if k == l {
            // End keys in order: the boundaries (by identity; edges of one
            // identity are one candidate), the carrier, then opaque.
            let from = (n != 0).then_some(routine);
            let mut ends: Vec<(EndKey, Option<&'i SnapshotGraphEdge>)> = Vec::new();
            if let Some(edges) = self.marking.boundary.get(&from) {
                let mut bs: Vec<(BoundaryEnd, &'i SnapshotGraphEdge)> = edges
                    .iter()
                    .map(|&e| (boundary_terminal(e, self.idx).0, e))
                    .collect();
                bs.sort_by(|a, b| a.0.cmp(&b.0));
                bs.dedup_by(|a, b| a.0.id == b.0.id);
                ends.extend(
                    bs.into_iter()
                        .map(|(b, e)| (EndKey::Boundary(Rc::new(b)), Some(e))),
                );
            }
            if n != 0 && self.dmin == Some(l) && self.marking.carriers.contains(routine) {
                ends.push((EndKey::Carrier, None));
            }
            if l == 1 && self.dag.opaque.contains(routine) {
                ends.push((EndKey::Opaque, None));
            }
            for (end, edge) in ends {
                if self.found.len() < self.limit {
                    self.found.push((n, end, edge));
                }
            }
            return;
        }
        let bit = 1u128 << l;
        let outs: Vec<(&'i str, &'i SnapshotGraphEdge)> = if n == 0 {
            self.dag.seeds.clone()
        } else {
            self.idx
                .outgoing_edges
                .get(routine)
                .into_iter()
                .flatten()
                .filter(|e| edge_has_hop(e))
                .filter_map(|&e| edge_to(e).map(|to| (to, e)))
                .filter(|&(to, _)| to != self.root_id)
                .collect()
        };
        let mut keyed: Vec<(String, &'i str, &'i SnapshotGraphEdge)> = Vec::new();
        for (to, e) in outs {
            if self.dag.info.get(to).map(|&(d, _)| d) != Some(k + 1) {
                continue;
            }
            let marked = self.marking.bits.get(to).is_some_and(|b| b & bit != 0);
            let opaque = n == 0 && l == 1 && self.dag.opaque.contains(to);
            if marked || opaque {
                let memo = self.hop_cache.get(e, self.idx);
                let json = memo
                    .projected
                    .as_ref()
                    .expect("a walked edge projects")
                    .json();
                keyed.push((json.to_string(), to, e));
            }
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        for group in keyed.chunk_by(|a, b| a.0 == b.0) {
            if self.found.len() >= self.limit {
                return;
            }
            let to = group[0].1;
            debug_assert!(
                group.iter().all(|g| g.1 == to),
                "equal hop JSON, one `toRoutineId`"
            );
            self.arena
                .push((to, group.iter().map(|g| g.2).collect(), n));
            self.descend(l, k + 1, self.arena.len() - 1);
        }
    }

    /// The prefix ending at arena slot `n`, root side first: each step's
    /// equal-JSON edges, the representative first.
    fn edges_to(&self, mut n: usize) -> Vec<Vec<&'i SnapshotGraphEdge>> {
        let mut steps = Vec::new();
        while n != 0 {
            let (_, edges, parent) = &self.arena[n];
            steps.push(edges.clone());
            n = *parent;
        }
        steps.reverse();
        steps
    }
}

/// `reconstructWitnessPaths(req)` with `limit:"all"` (→ HARD_PATH_CAP).
/// `reconstructWitnessPaths` (witness.ts) — the SINGLE witness implementation.
///
/// `cap` is the effective path cap (`witnessLimit`): default callers pass
/// `HARD_PATH_CAP`; the fingerprint query passes the user's `--witness` value.
/// Always tracks `truncated`, `incomplete`, and emits all 9 TS diagnostic kinds
/// (8 explicit + the `terminal-not-found` default-fallthrough) so the JSON
/// projection and the digest path agree on witness shape. The `(kind, detail)`
/// pairs mirror `projectFingerprintQuery`'s diag mapping (contracts/fingerprint-query.ts).
///
/// `hop_cache` and `dag_cache` are the root's (one pair per root);
/// `carrier_cache` may be shared by every root over `idx`.
///
/// Case C (#69 D3, #160 D8): the candidates are the root's own proofs
/// (`enumerate_proofs`) and the shortest paths from the fact's first hop to
/// its nearest ordinary carriers (`is_bfs_carrier`), read off the first hop's
/// DAG, plus the opaque call-site and op seeds; keyed (projected path, end
/// key), one per key, in key order, capped at `cap`.
fn reconstruct_witness_paths<'i>(
    root_id: &str,
    fact: &Fact,
    idx: &'i FingerprintIndexes,
    cap: usize,
    hop_cache: &mut HopCache<'i>,
    dag_cache: &mut DagCache<'i>,
    carrier_cache: &CarrierCache<'i>,
) -> WitnessOutcomeExt {
    let mut diagnostics: Vec<(String, Option<String>)> = Vec::new();

    if fact.provenance() == "direct" {
        // Case A: witnessOperationId → terminal "operation".
        if let Some(wo) = fact.witness_operation_id() {
            let ev = idx.operation_by_id.get(wo).copied();
            let hop = build_direct_terminal(TerminalKind::Operation, wo, ev, None);
            let incomplete = ev.is_none();
            if ev.is_none() {
                diagnostics.push((
                    "missing-operation-evidence".to_string(),
                    Some(wo.to_string()),
                ));
            }
            return WitnessOutcomeExt {
                paths: vec![WitnessPath {
                    hops: vec![Rc::new(hop)],
                    ..WitnessPath::default()
                }],
                truncated: false,
                incomplete,
                limit_hit: false,
                diagnostics,
                projected: None,
                twins: Vec::new(),
                ends: Vec::new(),
            };
        }
        // Case B: only witnessCallsiteId → terminal "callsite".
        if let Some(wc) = fact.witness_callsite_id() {
            let ev = idx.callsite_by_id.get(wc).copied();
            let hop = build_direct_terminal(TerminalKind::Callsite, wc, None, ev);
            let incomplete = ev.is_none();
            if ev.is_none() {
                diagnostics.push((
                    "missing-callsite-evidence".to_string(),
                    Some(wc.to_string()),
                ));
            }
            return WitnessOutcomeExt {
                paths: vec![WitnessPath {
                    hops: vec![Rc::new(hop)],
                    ..WitnessPath::default()
                }],
                truncated: false,
                incomplete,
                limit_hit: false,
                diagnostics,
                projected: None,
                twins: Vec::new(),
                ends: Vec::new(),
            };
        }
        // Direct with no witness anchor → synthetic + missing-witness-anchor (detail=subject).
        return WitnessOutcomeExt {
            paths: vec![WitnessPath {
                hops: vec![Rc::new(WitnessHop::Terminal {
                    evidence_kind: TerminalKind::Synthetic,
                    operation_id: None,
                    callsite_id: None,
                    display_text: format!("{} {}", fact.op(), fact.resource_kind()),
                    source_file: None,
                    line: None,
                    column: None,
                })],
                ..WitnessPath::default()
            }],
            truncated: false,
            incomplete: true,
            limit_hit: false,
            diagnostics: vec![(
                "missing-witness-anchor".to_string(),
                Some(fact.subject().to_string()),
            )],
            projected: None,
            twins: Vec::new(),
            ends: Vec::new(),
        };
    }

    // --- Case C: inherited fact (BFS) ---

    // The first hop's identity (#96 D5, #98 D2): see `fact_first_hop`.
    let Some(first_hop) = fact_first_hop(fact) else {
        // first-hop-not-found (no first-hop id at all: no op, event or call
        // site, see `fact_first_hop`) → detail = via.
        return WitnessOutcomeExt {
            paths: Vec::new(),
            truncated: false,
            incomplete: true,
            limit_hit: false,
            diagnostics: vec![(
                "first-hop-not-found".to_string(),
                Some(fact.via().to_string()),
            )],
            projected: None,
            twins: Vec::new(),
            ends: Vec::new(),
        };
    };

    // #69 D3: the root's own proofs first, then the BFS for ordinary carriers.
    // Both obey the first-hop contract, and an empty-path diagnostic is decided
    // over the combined set.
    let proofs = enumerate_proofs(root_id, fact, idx, cap, hop_cache);

    let empty: Vec<&SnapshotGraphEdge> = Vec::new();
    let out_from_root = idx.outgoing_edges.get(root_id).unwrap_or(&empty);
    let first_edges: Vec<&SnapshotGraphEdge> = out_from_root
        .iter()
        .filter(|e| is_first_hop(e, fact))
        .copied()
        .collect();
    if first_edges.is_empty() && proofs.paths.is_empty() {
        // first-hop-not-found → detail = the first-hop id (present here).
        return WitnessOutcomeExt {
            paths: Vec::new(),
            truncated: false,
            incomplete: true,
            limit_hit: false,
            diagnostics: vec![("first-hop-not-found".to_string(), Some(first_hop.id()))],
            projected: None,
            twins: Vec::new(),
            ends: Vec::new(),
        };
    }

    // --- Case C: the DAG witness (#160 D8, spec §14.3.1) ---
    //
    // The first hop's DAG (shared by every fact of the root that enters there),
    // the fact's carriers `C_f`, and `dmin`, the least distance of a reached
    // carrier. A carrier at `dmin` has no carrier before it on its shortest
    // path (that one would be nearer), so a witness still stops at the first
    // carrier. The carrier test is the ONE predicate `is_bfs_carrier`
    // (⟨issue 32⟩: the temp class is part of it). Precondition (#69 D3):
    // every inherited fact has a same-class ORDINARY producer reachable below
    // the root, or a same-class non-seed arena state AT the root (a proof);
    // pinned by `oracle_r3a3_inherited_keys_trace_to_a_direct_producer`
    // (`tests/r3/r3a3_oracles.rs`) over the source-only corpus. When it fails,
    // the candidate set is empty: `terminal-not-found`, `unknown`
    // conditionality, no ordered op. An EVENT first hop seeds every
    // subscriber; one that reaches no carrier gives no path, because only
    // carrier paths are read (#98).
    let dag = dag_cache.get(root_id, first_hop, &first_edges, idx);
    let carriers = carrier_cache.of(fact, idx);
    let dmin = carriers
        .iter()
        .filter_map(|c| dag.info.get(c).map(|&(d, _)| d))
        .min();
    let mut at_min: Vec<&str> = carriers
        .iter()
        .copied()
        .filter(|c| dmin.is_some() && dag.info.get(c).map(|&(d, _)| d) == dmin)
        .collect();
    at_min.sort_unstable();
    let marking = dag.marking(&at_min, dmin.unwrap_or(0), idx);

    // The candidate lengths, one trie walk each, ascending (spec §14.3.1 item
    // 4 (b)), until the CALLER's `cap + 1` candidates are found (item 4 (c)):
    // the lengths reachable from the marked seeds, 0 when the first hop itself
    // is a rule-B boundary, 1 for an opaque seed.
    let found = walk_marking(root_id, idx, &dag, &marking, hop_cache, cap + 1, dmin);
    let mut candidates: Vec<Candidate> = found
        .into_iter()
        .filter_map(|(steps, end, routine, edge)| {
            // A carrier's terminal is its first carrier fact. A routine
            // carries the fact by its subject, so only an inconsistent
            // hand-built index lacks one: no candidate, as the old search
            // gave none. A boundary's is the boundary (rule B).
            let terminal = match end {
                EndKey::Carrier => Some(terminal_hop_from_fact(
                    idx.direct_facts_by_routine
                        .get(routine)?
                        .iter()
                        .find(|d| is_bfs_carrier(d, fact))?,
                    idx,
                )),
                EndKey::Boundary(_) => Some(boundary_terminal(edge?, idx).1),
                EndKey::Opaque => None,
            };
            let opaque_end = (end == EndKey::Opaque).then_some(routine);
            Some(candidate(&steps, terminal, end, opaque_end, hop_cache, idx))
        })
        .collect();
    // The proofs join the stream by key, each ending at its producer's own
    // operation; a proof equal in key to another candidate is that candidate.
    // Under rule B a proof is cut at its first edge into dependency code, with
    // that boundary's terminal and identity (spec §14.3.5 item 5).
    let mut proof_candidates: Vec<Candidate> = proofs
        .paths
        .iter()
        .map(|(edges, producer_fact)| {
            let edges: Vec<&SnapshotGraphEdge> =
                edges.iter().map(|&e| &idx.typed_edges[e]).collect();
            let cut = edges
                .iter()
                .position(|e| edge_to(e).is_some_and(|to| idx.is_dependency(to)));
            let (prefix, terminal, end) = match cut {
                Some(i) => {
                    let (b, t) = boundary_terminal(edges[i], idx);
                    (&edges[..i], t, EndKey::Boundary(Rc::new(b)))
                }
                None => (
                    &edges[..],
                    terminal_hop_from_fact(&idx.capability_facts[*producer_fact], idx),
                    EndKey::Carrier,
                ),
            };
            let steps: Vec<Vec<&SnapshotGraphEdge>> = prefix.iter().map(|&e| vec![e]).collect();
            candidate(&steps, Some(terminal), end, None, hop_cache, idx)
        })
        .collect();
    proof_candidates.sort_by(|a, b| a.key_cmp(b));
    candidates.extend(proof_candidates);
    // Stable: a walk candidate stays ahead of an equal-key proof.
    candidates.sort_by(|a, b| a.key_cmp(b));
    // One per key. The others are its twins: projection drops the terminal, so
    // their conditionality still counts, the least restrictive winning (#69 D3).
    let mut merged: Vec<(Candidate, Vec<WitnessPath>)> = Vec::new();
    for c in candidates {
        match merged.last_mut() {
            Some((last, twins)) if last.key_cmp(&c) == std::cmp::Ordering::Equal => {
                twins.push(c.path)
            }
            _ => merged.push((c, Vec::new())),
        }
    }
    // On the cut (rule B off) the end key separates only `carrier` from
    // `opaque`, and today's merge (`key_cmp`, no end key) would count two such
    // candidates with one projection as one. An opaque seed's hop and a call
    // into a carrier differ in hop JSON, so this never fires; if it does, that
    // is a finding (spec §14.3.1 item 4 (c)). Under rule B one prefix may end
    // at several boundaries: distinct candidates (A3-01).
    debug_assert!(
        idx.boundary.is_some()
            || merged
                .windows(2)
                .all(|w| w[0].0.projected.key_cmp(&w[1].0.projected) != std::cmp::Ordering::Equal),
        "two witness candidates share a projected path"
    );
    let truncated = merged.len() > cap || proofs.truncated;
    merged.truncate(cap);

    for (c, _) in &merged {
        if let Some(r) = c.opaque_end {
            diagnostics.push((
                "opaque-or-unresolved-boundary".to_string(),
                Some(r.to_string()),
            ));
        }
    }
    if truncated {
        diagnostics.push(("path-limit-reached".to_string(), Some(format!("cap={cap}"))));
    }
    // Only the state and depth limits (#69 D3) — not a copy of `incomplete`,
    // which `terminal-not-found` also sets.
    let mut incomplete = proofs.incomplete;
    let mut limit_hit = proofs.incomplete;
    // The depth limit is per fact (spec §14.3.1 item 6): only a fact with no
    // carrier path and no proof, whose carrier lies behind the depth frontier.
    if dmin.is_none()
        && proofs.paths.is_empty()
        && dag.carrier_behind_frontier(root_id, &carriers, idx)
    {
        diagnostics.push((
            "depth-exceeded".to_string(),
            Some(format!("maxDepth={MAX_DEPTH}")),
        ));
        incomplete = true;
        limit_hit = true;
    }
    // The walk and the proofs report a limit with the same `(kind, detail)`;
    // one witness lists it once.
    for d in proofs.diagnostics {
        if !diagnostics.contains(&d) {
            diagnostics.push(d);
        }
    }
    if merged.is_empty() && !incomplete {
        // terminal-not-found, over the COMBINED set (#69 D3): no carrier path
        // is normal for a producer-origin fact. No detail (TS `default`).
        diagnostics.push(("terminal-not-found".to_string(), None));
        incomplete = true;
    }

    let mut paths: Vec<WitnessPath> = Vec::with_capacity(merged.len());
    let mut projected: Vec<ProjPath> = Vec::with_capacity(merged.len());
    let mut twins: Vec<WitnessPath> = Vec::new();
    let mut ends: Vec<Option<Rc<BoundaryEnd>>> = Vec::with_capacity(merged.len());
    for (c, t) in merged {
        paths.push(c.path);
        projected.push(c.projected);
        match c.end {
            // A group's conditionality is `unknown` (spec §14.3.5 item 4): its
            // twins count for nothing.
            EndKey::Boundary(b) => ends.push(Some(b)),
            _ => {
                ends.push(None);
                twins.extend(t);
            }
        }
    }
    // Spec D3: only a NON-EMPTY path set is "not known complete".
    let limit_hit = limit_hit && !paths.is_empty();
    WitnessOutcomeExt {
        paths,
        truncated,
        incomplete,
        limit_hit,
        diagnostics,
        projected: Some(projected),
        twins,
        ends,
    }
}

/// Calls: the caller and the routine it calls, with the call sites (`None`: an event or a trigger).
type SendCalls<'f> = HashMap<(&'f str, &'f str), Vec<Option<&'f str>>>;

/// The steps of a path, each with its equal-JSON edges.
type SendWay<'f> = Vec<Vec<&'f SnapshotGraphEdge>>;

/// One walked candidate: each step's equal-JSON edges, its end key, the
/// routine it ends at, and the boundary edge of a boundary end.
type Walked<'f> = (SendWay<'f>, EndKey, &'f str, Option<&'f SnapshotGraphEdge>);

/// The candidates of `marking` over `dag` (spec §14.3.1 item 4 (b)): one
/// trie walk per candidate length, ascending, until `limit` are found. The
/// lengths are the ones reachable from the marked seeds, 0 when a first hop
/// itself is a rule-B boundary, 1 for an opaque seed.
fn walk_marking<'i>(
    root_id: &str,
    idx: &'i FingerprintIndexes,
    dag: &WitDag<'i>,
    marking: &Marking<'i>,
    hop_cache: &mut HopCache<'i>,
    limit: usize,
    dmin: Option<usize>,
) -> Vec<Walked<'i>> {
    let mut lengths: u128 = dag
        .seeds
        .iter()
        .filter_map(|(to, _)| marking.bits.get(to))
        .fold(0, |a, b| a | b);
    if marking.boundary.contains_key(&None) {
        lengths |= 1;
    }
    if !dag.opaque.is_empty() {
        lengths |= 1 << 1;
    }
    let mut walk = TrieWalk {
        root_id,
        idx,
        dag,
        marking,
        hop_cache,
        arena: vec![("", Vec::new(), 0)],
        found: Vec::new(),
        limit,
        dmin,
    };
    for l in 0..=MAX_DEPTH {
        if lengths & (1u128 << l) != 0 && walk.found.len() < walk.limit {
            walk.descend(l, 0, 0);
        }
    }
    walk.found
        .iter()
        .map(|(n, end, edge)| (walk.edges_to(*n), end.clone(), walk.arena[*n].0, *edge))
        .collect()
}

/// The effect types whose every site the root reaches is its own row, not
/// only the cone's representative (fact 1 of the 2026-11-05 output review).
///
/// The cone keeps ONE inherited fact per key (`inherited_fact_key`): for a
/// resource-less kind that is one fact per root, the nearest (for HTTP one per
/// method and per how well the URL is known). Its witness
/// ([`reconstruct_witness_paths`]) follows only that fact's first hop, to the
/// nearest carriers. That answers "does the root commit?", but a COMMIT's
/// rows are read as the root's commit SITES (`explain`'s `commits:` list and
/// its counts, `prove may-commit`'s evidence, `commits-on-success-path`, the
/// ordering engine): a nearer COMMIT could hide ones farther down, also one
/// that the same root's writes witness through. For these types the rows come
/// from [`reconstruct_site_witnesses`] instead.
///
/// The same holds for every other resource-less kind: `explain`'s "UI at N
/// places", "errors at N places", … count rows, and far UI_MESSAGE and error
/// crossings could be hidden by nearer sites. A table write or an event keeps its one row per
/// table or event (presence is what those rows claim).
pub(crate) const SITE_ENUMERATED: &[&str] = &[
    "COMMIT",
    "UI_MESSAGE",
    "UI_CONFIRM",
    "UI_ERROR",
    "UI_WINDOW_OPEN",
    "UI_FILE_DIALOG",
    "UI_HYPERLINK",
    "UI_PROGRESS",
    "ERROR_THROW",
    "ERROR_IMPLICIT",
    "HTTP",
    "FILE",
    "BACKGROUND_TASK",
    "ISOLATED_STORAGE",
    "TELEMETRY",
];

/// [`SITE_ENUMERATED`], for readers outside the crate (the output tests).
pub const SITE_ENUMERATED_TYPES: &[&str] = SITE_ENUMERATED;

/// What [`reconstruct_site_witnesses`] found.
struct SiteWitnesses<'i> {
    /// One outcome per site in the root's own code (a carrier's direct fact,
    /// its terminal), then one holding every rule-B crossing behind which a
    /// carrier lies (each path ends at its crossing; the digest groups them by
    /// crossing). A site's outcome carries its own direct fact: the row's
    /// detail (an HTTP method, a storage or file operation) is the site's, not
    /// the representative's, so two representatives of one kind (another
    /// confidence, another argument source) that reach one site give one row.
    /// `true` (ENG-1303): the root's value rules the call, or every call behind the crossing, out.
    outcomes: Vec<(WitnessOutcomeExt, Option<&'i Fact>, bool)>,
    /// A routine at the depth bound may reach a carrier beyond it: the sites
    /// listed are not known to be all of them.
    partial: bool,
}

/// The witnesses of EVERY site of inherited fact `fact` that `root_id`
/// reaches ([`SITE_ENUMERATED`]): one breadth-first DAG from the root over all
/// its first hops, entered only where a carrier may be reached
/// ([`CarrierCache::reaching`]), and per site the shortest paths to it.
///
/// - A site is a direct fact of a primary carrier (`is_bfs_carrier`, the
///   witness's own carrier test), other than the root's own: those are its
///   direct rows. A carrier with two sites gives two outcomes (two
///   terminals), which the digest keys apart.
/// - Under rule B a path ends on entering dependency code, so every carrier
///   inside a dependency is reached through a crossing: each dependency
///   routine of the DAG (all of them may reach a carrier) is marked on its
///   own, and every crossing into it is a candidate.
///
/// `cap` bounds the paths per site and the paths per entered dependency
/// routine, never the sites or the crossings. With no site found, `outcomes`
/// is empty and the caller falls back to the representative's witness.
fn reconstruct_site_witnesses<'i>(
    root_id: &str,
    fact: &Fact,
    idx: &'i FingerprintIndexes,
    cap: usize,
    hop_cache: &mut HopCache<'i>,
    carrier_cache: &CarrierCache<'i>,
    site_dags: &mut HashMap<CarrierKey, Rc<WitDag<'i>>>,
) -> SiteWitnesses<'i> {
    // ENG-1331: a routine keeps one inherited HTTP call per method
    // (`capability_cone::inherited_fact_key`). It stands for every call with the method, so its
    // sites are asked for without its URL: by the URL's source, the others got no row.
    let any_url: Fact;
    let fact = if http_method_of(fact).is_some() {
        let mut fields = fact.fields();
        fields.resource_arg_source = None;
        any_url = fields.into();
        &any_url
    } else {
        fact
    };
    let carriers = carrier_cache.of(fact, idx);
    let dag = Rc::clone(site_dags.entry(CarrierKey::of(fact)).or_insert_with(|| {
        let keep = carrier_cache.reaching(fact, idx);
        let mut seeds: Vec<(&'i str, &'i SnapshotGraphEdge)> = idx
            .outgoing_edges
            .get(root_id)
            .into_iter()
            .flatten()
            .filter(|e| edge_has_hop(e))
            .filter_map(|&e| edge_to(e).map(|to| (to, e)))
            .collect();
        seeds.sort_by(|a, b| a.0.cmp(b.0));
        Rc::new(WitDag::build_reach(root_id, seeds, idx, &keep))
    }));

    // Close a candidate set: one per key in key order, the others its twins
    // (their conditionality still counts), at most `cap`.
    let close = |mut candidates: Vec<Candidate<'i>>, walk_truncated: bool| {
        candidates.sort_by(|a, b| a.key_cmp(b));
        let mut merged: Vec<(Candidate, Vec<WitnessPath>)> = Vec::new();
        for c in candidates {
            match merged.last_mut() {
                Some((last, twins)) if last.key_cmp(&c) == std::cmp::Ordering::Equal => {
                    twins.push(c.path)
                }
                _ => merged.push((c, Vec::new())),
            }
        }
        let truncated = walk_truncated || merged.len() > cap;
        merged.truncate(cap);
        let mut out = WitnessOutcomeExt {
            paths: Vec::with_capacity(merged.len()),
            truncated,
            incomplete: false,
            limit_hit: false,
            diagnostics: if truncated {
                vec![("path-limit-reached".to_string(), Some(format!("cap={cap}")))]
            } else {
                Vec::new()
            },
            projected: Some(Vec::with_capacity(merged.len())),
            twins: Vec::new(),
            ends: Vec::with_capacity(merged.len()),
        };
        for (c, t) in merged {
            out.paths.push(c.path);
            out.projected.as_mut().expect("set above").push(c.projected);
            match c.end {
                // A group's conditionality is `unknown`: its twins count for
                // nothing (as in `reconstruct_witness_paths`).
                EndKey::Boundary(b) => out.ends.push(Some(b)),
                _ => {
                    out.ends.push(None);
                    out.twins.extend(t);
                }
            }
        }
        out
    };

    let mut outcomes = Vec::new();
    // The sites in primary code, by carrier routine.
    let mut reached: Vec<(&'i str, usize)> = carriers
        .iter()
        .copied()
        .filter(|&c| c != root_id && !idx.is_dependency(c))
        .filter_map(|c| dag.info.get(c).map(|&(d, _)| (c, d)))
        .collect();
    reached.sort_unstable();
    for (c, d) in reached {
        let marking = dag.marking(&[c], d, idx);
        let found = walk_marking(root_id, idx, &dag, &marking, hop_cache, cap + 1, Some(d));
        let walk_truncated = found.len() > cap;
        let sites = idx
            .direct_facts_by_routine
            .get(c)
            .into_iter()
            .flatten()
            .copied()
            .filter(|s| is_bfs_carrier(s, fact));
        for site in sites {
            let terminal = terminal_hop_from_fact(site, idx);
            let mut close_ways = |ways: &mut dyn Iterator<Item = &SendWay<'i>>, truncated| {
                let candidates: Vec<Candidate> = ways
                    .map(|steps| {
                        let terminal = Some(terminal.clone());
                        candidate(steps, terminal, EndKey::Carrier, None, hop_cache, idx)
                    })
                    .collect();
                (!candidates.is_empty()).then(|| close(candidates, truncated))
            };
            let sends = idx.sends(root_id, site);
            let outcome = match sends {
                None | Some(None) => {
                    let carried = found.iter().filter(|w| w.1 == EndKey::Carrier);
                    close_ways(&mut carried.map(|w| &w.0), walk_truncated)
                }
                Some(Some(_)) => {
                    let ways = idx.ways_to_send(root_id, site, cap + 1);
                    let truncated = ways.len() > cap;
                    // Only through a dependency: the row stays, and says that its path is missing.
                    close_ways(&mut ways.iter(), truncated).or_else(|| {
                        let mut none = close(Vec::new(), false);
                        none.incomplete = true;
                        Some(none)
                    })
                }
            };
            outcomes.extend(outcome.map(|o| (o, Some(site), sends == Some(None))));
        }
    }
    // The crossings: every edge from the root or a primary routine of the DAG
    // into a dependency routine of it (each a leaf that may reach a carrier),
    // shortest or not: each call site is its own entry point. A crossing's
    // paths are the shortest paths to the routine it leaves.
    // First those that may send, then the others.
    let mut by_source: BTreeMap<(bool, Option<&'i str>), Vec<&'i SnapshotGraphEdge>> =
        BTreeMap::new();
    // ENG-1303: ruled out is one behind which only calls with a chosen method lie, none of which the
    // root's value picks over it.
    let chosen: Vec<&Fact> = (carriers.iter())
        .filter_map(|c| idx.direct_facts_by_routine.get(*c))
        .flatten()
        .copied()
        .filter(|s| is_bfs_carrier(s, fact) && idx.sends(root_id, s).is_some())
        .collect();
    let picked = (!chosen.is_empty()).then(|| {
        (
            carrier_cache.reaching_unchosen(fact, idx),
            idx.calls_to_send(root_id, &chosen),
        )
    });
    let may_send = |from: &str, to: &str, e: &SnapshotGraphEdge| {
        picked.as_ref().is_none_or(|(unchosen, calls)| {
            let at = edge_callsite_id(e);
            unchosen.contains(to)
                || calls.get(&(from, to)).is_some_and(|sites| {
                    at.is_none() || sites.iter().any(|s| s.is_none() || *s == at)
                })
        })
    };
    for &(to, e) in &dag.seeds {
        if idx.is_dependency(to) {
            let key = (!may_send(root_id, to, e), None);
            by_source.entry(key).or_default().push(e);
        }
    }
    for (&u, &(d, _)) in &dag.info {
        if idx.is_dependency(u) || d >= MAX_DEPTH {
            continue;
        }
        for &e in idx.outgoing_edges.get(u).into_iter().flatten() {
            if edge_has_hop(e)
                && let Some(v) = edge_to(e)
                    .filter(|&v| v != root_id && idx.is_dependency(v) && dag.info.contains_key(v))
            {
                let key = (!may_send(u, v, e), Some(u));
                by_source.entry(key).or_default().push(e);
            }
        }
    }
    let mut groups: BTreeMap<String, (Vec<Candidate>, bool, bool)> = BTreeMap::new();
    for ((ruled_out, u), edges) in by_source {
        let (prefixes, truncated): (Vec<Vec<Vec<&'i SnapshotGraphEdge>>>, bool) = match u {
            None => (vec![Vec::new()], false),
            Some(u) => {
                let d = dag.info[u].0;
                let marking = dag.marking(&[u], d, idx);
                let found = walk_marking(root_id, idx, &dag, &marking, hop_cache, cap + 1, Some(d));
                let truncated = found.len() > cap;
                let prefixes = found
                    .into_iter()
                    .filter(|(_, end, _, _)| *end == EndKey::Carrier)
                    .map(|(steps, _, _, _)| steps)
                    .collect();
                (prefixes, truncated)
            }
        };
        let mut ends: Vec<(BoundaryEnd, WitnessHop)> =
            edges.iter().map(|&e| boundary_terminal(e, idx)).collect();
        ends.sort_by(|a, b| a.0.cmp(&b.0));
        ends.dedup_by(|a, b| a.0.id == b.0.id);
        for (end, terminal) in ends {
            let new = || (Vec::new(), false, ruled_out);
            let group = groups.entry(end.id.clone()).or_insert_with(new);
            if ruled_out && !group.2 {
                continue;
            }
            group.1 |= truncated;
            let end = EndKey::Boundary(Rc::new(end));
            for steps in &prefixes {
                group.0.push(candidate(
                    steps,
                    Some(terminal.clone()),
                    end.clone(),
                    None,
                    hop_cache,
                    idx,
                ));
            }
        }
    }
    for (_, (candidates, truncated, ruled_out)) in groups {
        if !candidates.is_empty() {
            outcomes.push((close(candidates, truncated), None, ruled_out));
        }
    }
    SiteWitnesses {
        outcomes,
        partial: !dag.depth_frontier.is_empty(),
    }
}

/// The marker [`DigestEntryResult::partial_site_types`] carries when the
/// root's crossing rows may not be all its entry points (`entry_points_partial`).
pub(crate) const ENTRY_POINTS: &str = "ENTRY_POINTS";

/// Whether a root's crossing rows (`row_crossings`, boundary ids) may miss an
/// entry point: under rule B, every crossing the root can take toward any
/// effect (one DAG over all its first hops, entered only where an effect may
/// be reached, `CarrierCache::reaching_any`) that has no row, or a routine at
/// the depth bound with such a callee left. A table write or event behind a
/// second crossing keeps its one row at the nearer crossing, so that second
/// crossing has no row: its entry-point count is then a lower bound.
fn entry_points_partial<'i>(
    root_id: &str,
    idx: &'i FingerprintIndexes,
    carrier_cache: &CarrierCache<'i>,
    include_reads: bool,
    row_crossings: &BTreeSet<&str>,
) -> bool {
    if idx.boundary.is_none() {
        return false;
    }
    let keep = carrier_cache.reaching_any(idx, include_reads);
    let seeds: Vec<(&'i str, &'i SnapshotGraphEdge)> = idx
        .outgoing_edges
        .get(root_id)
        .into_iter()
        .flatten()
        .filter(|e| edge_has_hop(e))
        .filter_map(|&e| edge_to(e).map(|to| (to, e)))
        .collect();
    let dag = WitDag::build_reach(root_id, seeds, idx, &keep);
    if !dag.depth_frontier.is_empty() {
        return true;
    }
    let missing =
        |e: &SnapshotGraphEdge| !row_crossings.contains(boundary_terminal(e, idx).0.id.as_str());
    if dag
        .seeds
        .iter()
        .any(|&(to, e)| idx.is_dependency(to) && missing(e))
    {
        return true;
    }
    dag.info.iter().any(|(&u, &(d, _))| {
        !idx.is_dependency(u)
            && d < MAX_DEPTH
            && idx.outgoing_edges.get(u).into_iter().flatten().any(|&e| {
                edge_has_hop(e)
                    && edge_to(e).is_some_and(|v| {
                        v != root_id && idx.is_dependency(v) && dag.info.contains_key(v)
                    })
                    && missing(e)
            })
    })
}

/// A [`Candidate`] over the raw path `steps` (+ `terminal`): each step's
/// equal-JSON edges, the first the representative and the rest its
/// alternatives. Hops and projections come from the root's [`HopCache`].
fn candidate<'i>(
    steps: &[Vec<&'i SnapshotGraphEdge>],
    terminal: Option<WitnessHop>,
    end: EndKey,
    opaque_end: Option<&'i str>,
    hop_cache: &mut HopCache<'i>,
    idx: &FingerprintIndexes,
) -> Candidate<'i> {
    let memos: Vec<Rc<NodeMemo>> = steps.iter().map(|s| hop_cache.get(s[0], idx)).collect();
    let projected = ProjPath(
        memos
            .iter()
            .map(|m| Rc::clone(m.projected.as_ref().expect("a walked edge projects")))
            .collect(),
    );
    let mut hops: Vec<Rc<WitnessHop>> = memos.iter().map(|m| Rc::clone(&m.hop)).collect();
    hops.extend(terminal.map(Rc::new));
    let alternatives = steps
        .iter()
        .enumerate()
        .flat_map(|(i, s)| s[1..].iter().map(move |&e| (i, e)))
        .map(|(i, e)| (i, Rc::clone(&hop_cache.get(e, idx).hop)))
        .collect();
    Candidate {
        projected,
        end,
        path: WitnessPath { hops, alternatives },
        opaque_end,
    }
}

impl<'i> WitDag<'i> {
    /// Spec §14.3.1 item 6: is a carrier reachable from this DAG's depth
    /// frontier? A reverse walk from the carriers over their ancestors (never
    /// through the root), stopped at the first frontier routine; at worst it
    /// visits every ancestor of the carriers. Answered once per carrier set and
    /// cached, and never asked when the frontier is empty.
    fn carrier_behind_frontier(
        &self,
        root_id: &str,
        carriers: &std::collections::HashSet<&'i str>,
        idx: &FingerprintIndexes,
    ) -> bool {
        if self.depth_frontier.is_empty() {
            return false;
        }
        let mut key: Vec<&'i str> = carriers.iter().copied().collect();
        key.sort_unstable();
        if let Some(&hit) = self.behind_frontier.borrow().get(&key) {
            return hit;
        }
        let mut seen: std::collections::HashSet<&str> = carriers.iter().copied().collect();
        let mut queue: std::collections::VecDeque<&str> = seen.iter().copied().collect();
        let mut hit = false;
        while let Some(v) = queue.pop_front() {
            if self.depth_frontier.contains(v) {
                hit = true;
                break;
            }
            for u in idx.incoming_edges.get(v).into_iter().flatten() {
                if u != root_id && seen.insert(u.as_str()) {
                    queue.push_back(u.as_str());
                }
            }
        }
        self.behind_frontier.borrow_mut().insert(key, hit);
        hit
    }
}

// ===========================================================================
// hop-projection.ts — QueryWitnessHop + projectPath
// ===========================================================================

/// `QueryWitnessHop` — the projected hop. Field order = the TS literal order in
/// `projectHop` PER variant (see hop-projection.ts). Custom Serialize emits in
/// declaration order, None/undefined OMITTED.
#[derive(Debug, Clone)]
pub struct QueryWitnessHop {
    pub kind: &'static str,
    pub from_routine_id: String,
    pub from_display: String,
    pub to_routine_id: Option<String>,
    pub to_display: Option<String>,
    pub callee_display: Option<String>,
    pub callsite_id: Option<String>,
    pub event_id: Option<String>,
    pub target_app_guid: Option<String>,
    pub edge_kind: Option<String>,
    pub anchor: Option<HopAnchor>,
    pub receiver_type: Option<String>,
    pub interface_name: Option<String>,
    pub candidate_count: Option<usize>,
    /// #96: the firing record operation of an `implicit-trigger` hop (else
    /// `None`). Internal: neither serializer emits it (N5). The ordering
    /// engine keys the hop's call link by it, and `build_canonical_key` uses
    /// it in the hop's site slot, because a trigger hop has no call site.
    pub operation_id: Option<String>,
}

/// One projected hop with its `query_hop_json`, built once and shared (`Rc`) by
/// every path through the same witness-arena node.
/// The JSON is built on first use: only a merge tiebreak between two
/// different hops at the same position reads it.
#[derive(Debug)]
struct ProjHop {
    hop: QueryWitnessHop,
    json: std::cell::OnceCell<String>,
}

impl ProjHop {
    fn new(hop: QueryWitnessHop) -> Rc<ProjHop> {
        Rc::new(ProjHop {
            hop,
            json: std::cell::OnceCell::new(),
        })
    }

    fn json(&self) -> &str {
        self.json.get_or_init(|| query_hop_json(&self.hop))
    }
}

/// A projected witness path as shared hops. It stands in for the pair
/// `(Vec<QueryWitnessHop>, query_hops_json(..))` the digest merge used to carry
/// per path: `key_cmp` is exactly `(len, query_hops_json)` order and equal keys
/// are exactly equal JSON. That holds because `query_hops_json` is
/// `"[" + join(",", query_hop_json) + "]"` and one hop's JSON text (a complete
/// object with escaped strings) is never a proper prefix of another's, so the
/// first differing hop decides the whole-string order.
///
/// Why it exists: on dense call graphs a root's paths share long prefixes, and
/// materializing every path's hops and JSON string cost Σ(path length × hop
/// size) in allocations (many millions of hops on a large workspace).
#[derive(Debug, Clone)]
struct ProjPath(Vec<Rc<ProjHop>>);

impl ProjPath {
    fn from_hops(hops: Vec<QueryWitnessHop>) -> ProjPath {
        ProjPath(hops.into_iter().map(ProjHop::new).collect())
    }

    fn key_cmp(&self, other: &ProjPath) -> std::cmp::Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| {
            for (a, b) in self.0.iter().zip(&other.0) {
                if Rc::ptr_eq(a, b) {
                    continue;
                }
                match a.json().cmp(b.json()) {
                    std::cmp::Ordering::Equal => {}
                    o => return o,
                }
            }
            std::cmp::Ordering::Equal
        })
    }

    fn materialize(&self) -> Vec<QueryWitnessHop> {
        self.0.iter().map(|h| h.hop.clone()).collect()
    }
}

#[derive(Debug, Clone)]
pub struct HopAnchor {
    pub file: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

fn hop_anchor(
    source_file: &Option<String>,
    line: Option<u32>,
    column: Option<u32>,
) -> Option<HopAnchor> {
    let file = source_file.as_ref()?;
    // normalizeAnchorPath(file, workspaceRoot): `ws:`-prefixed paths never start with
    // the absolute workspace root → returned verbatim (with `\` → `/`, no-op for ASCII corpus).
    Some(HopAnchor {
        file: file.replace('\\', "/"),
        line,
        column,
    })
}

/// `projectHop` (hop-projection.ts). Terminal hops → None (evidence, not edges).
fn project_hop(
    hop: &WitnessHop,
    from_id: &str,
    from_display: &str,
    idx: &FingerprintIndexes,
) -> Option<QueryWitnessHop> {
    let resolve_to_display = |routine_id: &str, hop_routine_display: &str| -> String {
        idx.routine_display_by_id
            .get(routine_id)
            .cloned()
            .unwrap_or_else(|| hop_routine_display.to_string())
    };

    match hop {
        WitnessHop::Terminal { .. } => None,
        WitnessHop::Call {
            routine_id,
            routine_display,
            callee_display,
            callsite_id,
            source_file,
            line,
            column,
        } => Some(QueryWitnessHop {
            kind: "call",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: Some(callee_display.clone()),
            callsite_id: Some(callsite_id.clone()),
            event_id: None,
            target_app_guid: None,
            edge_kind: Some("direct-call".to_string()),
            anchor: hop_anchor(source_file, *line, *column),
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        }),
        WitnessHop::ObjectRun {
            routine_id,
            routine_display,
            target_display,
            resolved,
            callsite_id,
            source_file,
            line,
            column,
            ..
        } => Some(QueryWitnessHop {
            kind: "object-run",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: if *resolved {
                Some(routine_id.clone())
            } else {
                None
            },
            to_display: if *resolved {
                Some(resolve_to_display(routine_id, routine_display))
            } else {
                None
            },
            callee_display: target_display.clone(),
            callsite_id: callsite_id.clone(),
            event_id: None,
            target_app_guid: None,
            edge_kind: Some(
                if *resolved {
                    "object-run-resolved"
                } else {
                    "object-run-unresolved"
                }
                .to_string(),
            ),
            anchor: hop_anchor(source_file, *line, *column),
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        }),
        WitnessHop::EventDispatch {
            routine_id,
            routine_display,
            event_id,
            ..
        } => Some(QueryWitnessHop {
            kind: "event-dispatch",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: None,
            callsite_id: None,
            event_id: Some(event_id.clone()),
            target_app_guid: None,
            edge_kind: Some("event-dispatch".to_string()),
            anchor: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        }),
        // ENG-691: the test runner runs the handler; the link keeps its synthetic site.
        WitnessHop::TestHandler {
            routine_id,
            routine_display,
            operation_id,
        } => Some(QueryWitnessHop {
            kind: "test-handler",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: None,
            callsite_id: None,
            event_id: None,
            target_app_guid: None,
            edge_kind: Some("test-handler".to_string()),
            anchor: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: Some(operation_id.clone()),
        }),
        // ENG-691: a builtin's platform event, at the raising call's site.
        WitnessHop::PlatformEvent {
            routine_id,
            routine_display,
            event_id,
            callsite_id,
            ..
        } => Some(QueryWitnessHop {
            kind: "platform-event",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: None,
            callsite_id: Some(callsite_id.clone()),
            event_id: Some(event_id.clone()),
            target_app_guid: None,
            edge_kind: Some("platform-event".to_string()),
            anchor: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        }),
        WitnessHop::VariableTypedCall {
            routine_id,
            routine_display,
            receiver_type,
            callee_display,
            callsite_id,
            source_file,
            line,
            column,
            ..
        } => Some(QueryWitnessHop {
            kind: "variable-typed-call",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: callee_display.clone(),
            callsite_id: Some(callsite_id.clone()),
            event_id: None,
            target_app_guid: None,
            edge_kind: Some("variable-typed-call".to_string()),
            anchor: hop_anchor(source_file, *line, *column),
            receiver_type: Some(receiver_type.clone()),
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        }),
        WitnessHop::InterfaceDispatch {
            routine_id,
            routine_display,
            interface_name,
            candidate_count,
            callee_display,
            callsite_id,
            source_file,
            line,
            column,
        } => Some(QueryWitnessHop {
            kind: "interface-dispatch",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: callee_display.clone(),
            callsite_id: Some(callsite_id.clone()),
            event_id: None,
            target_app_guid: None,
            edge_kind: Some("interface-dispatch".to_string()),
            anchor: hop_anchor(source_file, *line, *column),
            receiver_type: None,
            interface_name: Some(interface_name.clone()),
            candidate_count: Some(*candidate_count),
            operation_id: None,
        }),
        WitnessHop::ImplicitTrigger {
            routine_id,
            routine_display,
            operation_id,
            source_file,
            line,
            column,
            ..
        } => Some(QueryWitnessHop {
            kind: "implicit-trigger",
            from_routine_id: from_id.to_string(),
            from_display: from_display.to_string(),
            to_routine_id: Some(routine_id.clone()),
            to_display: Some(resolve_to_display(routine_id, routine_display)),
            callee_display: None,
            callsite_id: None,
            event_id: None,
            target_app_guid: None,
            edge_kind: Some("implicit-trigger".to_string()),
            anchor: hop_anchor(source_file, *line, *column),
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: Some(operation_id.clone()),
        }),
    }
}

/// `projectPath` (hop-projection.ts). Terminal hops dropped; from-chains head-to-tail.
fn project_path(
    path: &WitnessPath,
    root_id: &str,
    root_display: &str,
    idx: &FingerprintIndexes,
) -> Vec<QueryWitnessHop> {
    let mut hops: Vec<QueryWitnessHop> = Vec::new();
    let mut prev_destination: String = root_id.to_string();

    for hop in path.hops.iter().map(|h| &**h) {
        if matches!(hop, WitnessHop::Terminal { .. }) {
            continue;
        }
        let from_id = prev_destination.clone();
        let from_display = if from_id == root_id {
            root_display.to_string()
        } else {
            idx.routine_display_by_id
                .get(&from_id)
                .cloned()
                .unwrap_or_else(|| from_id.clone())
        };
        if let Some(projected) = project_hop(hop, &from_id, &from_display, idx) {
            hops.push(projected);
        }
        // Advance: hop.routineId is the edge destination for every non-terminal hop.
        if let Some(rid) = hop.routine_id() {
            prev_destination = rid.to_string();
        }
    }

    hops
}

// ===========================================================================
// JSON.stringify TIEBREAK SERIALIZERS — byte-identical to V8 JSON.stringify.
// No whitespace, declaration field order, None/undefined OMITTED.
// ===========================================================================

/// JSON-escape a string per V8 JSON.stringify (standard JSON escaping).
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    json_escape_into(&mut out, s);
    out
}

/// [`json_escape`] appended to `out` — no intermediate `String` per field.
fn json_escape_into(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `"key":` appended to `s`, with the comma when a field was already written.
fn json_key_into(s: &mut String, written: &mut bool, key: &str) {
    if *written {
        s.push(',');
    }
    json_escape_into(s, key);
    s.push(':');
    *written = true;
}

/// `JSON.stringify(ValueSource)` — for factEquivalent's resourceArgSource compare.
/// Field order = the snapshot SnapValueSource declaration order (= al-sem ValueSource).
fn value_source_json(vs: &SnapValueSource) -> String {
    match vs {
        SnapValueSource::Literal { value } => {
            format!("{{\"kind\":\"literal\",\"value\":{}}}", json_escape(value))
        }
        SnapValueSource::Enum { enum_name, member } => {
            let mut s = format!(
                "{{\"kind\":\"enum\",\"enumName\":{}",
                json_escape(enum_name)
            );
            if let Some(m) = member {
                s.push_str(&format!(",\"member\":{}", json_escape(m)));
            }
            s.push('}');
            s
        }
        SnapValueSource::ConstantVar {
            var_name,
            initializer,
        } => {
            format!(
                "{{\"kind\":\"constant-var\",\"varName\":{},\"initializer\":{}}}",
                json_escape(var_name),
                value_source_json(initializer)
            )
        }
        SnapValueSource::Parameter { index, var_name } => {
            format!(
                "{{\"kind\":\"parameter\",\"index\":{},\"varName\":{}}}",
                index,
                json_escape(var_name)
            )
        }
        SnapValueSource::TableField {
            table_id,
            field_name,
        } => {
            format!(
                "{{\"kind\":\"table-field\",\"tableId\":{},\"fieldName\":{}}}",
                json_escape(table_id),
                json_escape(field_name)
            )
        }
        SnapValueSource::Expression => "{\"kind\":\"expression\"}".to_string(),
        SnapValueSource::Unknown => "{\"kind\":\"unknown\"}".to_string(),
    }
}

/// `JSON.stringify(WitnessHop[])` — RAW witness hops, for the witness final-sort tiebreak.
/// Field order = the TS WitnessHop union literal order per variant (witness.ts). Optional
/// (undefined) fields OMITTED. Used ONLY for sort stability (never emitted to golden).
/// Production builds the same string per hop (`reconstruct_witness_paths`'s
/// `NodeMemo`); this whole-path form is the tests' reference.
#[cfg(test)]
fn witness_hops_json(hops: &[Rc<WitnessHop>]) -> String {
    let mut s = String::from("[");
    for (i, hop) in hops.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&witness_hop_json(hop));
    }
    s.push(']');
    s
}

fn opt_num(s: &mut String, written: &mut bool, key: &str, v: Option<u32>) {
    if let Some(n) = v {
        json_key_into(s, written, key);
        let _ = write!(s, "{n}");
    }
}

fn opt_str(s: &mut String, written: &mut bool, key: &str, v: &Option<String>) {
    if let Some(val) = v {
        json_key_into(s, written, key);
        json_escape_into(s, val);
    }
}

fn req_str(s: &mut String, written: &mut bool, key: &str, v: &str) {
    json_key_into(s, written, key);
    json_escape_into(s, v);
}

/// One raw hop's JSON (witness.ts field order). The witness order is the
/// projected key now; tests still read raw paths through it.
#[cfg(test)]
fn witness_hop_json(hop: &WitnessHop) -> String {
    let mut s = String::from("{");
    let mut w = false;
    match hop {
        // WitnessHop union literal field order (witness.ts):
        WitnessHop::Call {
            routine_id,
            routine_display,
            callee_display,
            callsite_id,
            source_file,
            line,
            column,
        } => {
            req_str(&mut s, &mut w, "kind", "call");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "calleeDisplay", callee_display);
            req_str(&mut s, &mut w, "callsiteId", callsite_id);
            opt_str(&mut s, &mut w, "sourceFile", source_file);
            opt_num(&mut s, &mut w, "line", *line);
            opt_num(&mut s, &mut w, "column", *column);
        }
        WitnessHop::ObjectRun {
            routine_id,
            routine_display,
            target_display,
            resolved,
            callsite_id,
            source_file,
            line,
            column,
            ..
        } => {
            req_str(&mut s, &mut w, "kind", "object-run");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            opt_str(&mut s, &mut w, "targetDisplay", target_display);
            // resolved: boolean (always present)
            json_key_into(&mut s, &mut w, "resolved");
            let _ = write!(s, "{resolved}");
            opt_str(&mut s, &mut w, "callsiteId", callsite_id);
            opt_str(&mut s, &mut w, "sourceFile", source_file);
            opt_num(&mut s, &mut w, "line", *line);
            opt_num(&mut s, &mut w, "column", *column);
        }
        WitnessHop::EventDispatch {
            routine_id,
            routine_display,
            event_id,
            event_display,
        } => {
            req_str(&mut s, &mut w, "kind", "event-dispatch");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "eventId", event_id);
            req_str(&mut s, &mut w, "eventDisplay", event_display);
        }
        WitnessHop::TestHandler {
            routine_id,
            routine_display,
            operation_id,
        } => {
            req_str(&mut s, &mut w, "kind", "test-handler");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "operationId", operation_id);
        }
        WitnessHop::PlatformEvent {
            routine_id,
            routine_display,
            event_id,
            event_display,
            callsite_id,
            ..
        } => {
            req_str(&mut s, &mut w, "kind", "platform-event");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "eventId", event_id);
            req_str(&mut s, &mut w, "eventDisplay", event_display);
            req_str(&mut s, &mut w, "callsiteId", callsite_id);
        }
        WitnessHop::VariableTypedCall {
            routine_id,
            routine_display,
            receiver_type,
            callee_display,
            callsite_id,
            source_file,
            line,
            column,
            ..
        } => {
            req_str(&mut s, &mut w, "kind", "variable-typed-call");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "receiverType", receiver_type);
            opt_str(&mut s, &mut w, "calleeDisplay", callee_display);
            req_str(&mut s, &mut w, "callsiteId", callsite_id);
            opt_str(&mut s, &mut w, "sourceFile", source_file);
            opt_num(&mut s, &mut w, "line", *line);
            opt_num(&mut s, &mut w, "column", *column);
        }
        WitnessHop::InterfaceDispatch {
            routine_id,
            routine_display,
            interface_name,
            candidate_count,
            callee_display,
            callsite_id,
            source_file,
            line,
            column,
        } => {
            req_str(&mut s, &mut w, "kind", "interface-dispatch");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "interfaceName", interface_name);
            json_key_into(&mut s, &mut w, "candidateCount");
            let _ = write!(s, "{candidate_count}");
            opt_str(&mut s, &mut w, "calleeDisplay", callee_display);
            req_str(&mut s, &mut w, "callsiteId", callsite_id);
            opt_str(&mut s, &mut w, "sourceFile", source_file);
            opt_num(&mut s, &mut w, "line", *line);
            opt_num(&mut s, &mut w, "column", *column);
        }
        WitnessHop::ImplicitTrigger {
            routine_id,
            routine_display,
            operation_id,
            trigger_kind,
            fires,
            source_file,
            line,
            column,
        } => {
            req_str(&mut s, &mut w, "kind", "implicit-trigger");
            req_str(&mut s, &mut w, "routineId", routine_id);
            req_str(&mut s, &mut w, "routineDisplay", routine_display);
            req_str(&mut s, &mut w, "triggerKind", trigger_kind);
            req_str(&mut s, &mut w, "operationId", operation_id);
            let f = match fires {
                TriggerFires::Always => "always",
                TriggerFires::Maybe => "maybe",
            };
            req_str(&mut s, &mut w, "fires", f);
            opt_str(&mut s, &mut w, "sourceFile", source_file);
            opt_num(&mut s, &mut w, "line", *line);
            opt_num(&mut s, &mut w, "column", *column);
        }
        WitnessHop::Terminal {
            evidence_kind,
            operation_id,
            callsite_id,
            display_text,
            source_file,
            line,
            column,
        } => {
            req_str(&mut s, &mut w, "kind", "terminal");
            let ek = match evidence_kind {
                TerminalKind::Operation => "operation",
                TerminalKind::Callsite => "callsite",
                TerminalKind::Synthetic => "synthetic",
            };
            req_str(&mut s, &mut w, "evidenceKind", ek);
            opt_str(&mut s, &mut w, "operationId", operation_id);
            opt_str(&mut s, &mut w, "callsiteId", callsite_id);
            req_str(&mut s, &mut w, "displayText", display_text);
            opt_str(&mut s, &mut w, "sourceFile", source_file);
            opt_num(&mut s, &mut w, "line", *line);
            opt_num(&mut s, &mut w, "column", *column);
        }
    }
    s.push('}');
    s
}

/// `JSON.stringify(QueryWitnessHop[])` — projected hops, for the digest merge tiebreak
/// + exact-dup dedupe. Field order = the QueryWitnessHop literal per projectHop variant.
///
/// Optional (undefined) fields OMITTED.
#[cfg(test)]
fn query_hops_json(hops: &[QueryWitnessHop]) -> String {
    let mut s = String::from("[");
    for (i, hop) in hops.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&query_hop_json(hop));
    }
    s.push(']');
    s
}

fn query_hop_json(hop: &QueryWitnessHop) -> String {
    // Field order = QueryWitnessHop literal in projectHop (per-kind, but the object
    // literal lists the same field sequence). projectHop builds each variant in the
    // order: kind, fromRoutineId, fromDisplay, toRoutineId, toDisplay, calleeDisplay,
    // callsiteId, eventId, targetAppGuid, edgeKind, receiverType, interfaceName,
    // candidateCount, anchor — BUT the exact V8 order is the literal order PER variant.
    // The TS literals place `anchor` LAST in call/object-run/var-typed/iface/dep-export
    // and `edgeKind` last in event-dispatch (no anchor). We reproduce per-kind below.
    let mut s = String::from("{");
    let mut w = false;
    match hop.kind {
        "call" => {
            req_str(&mut s, &mut w, "kind", "call");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "calleeDisplay", &hop.callee_display);
            opt_str(&mut s, &mut w, "callsiteId", &hop.callsite_id);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
            opt_anchor(&mut s, &mut w, "anchor", &hop.anchor);
        }
        "object-run" => {
            req_str(&mut s, &mut w, "kind", "object-run");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "calleeDisplay", &hop.callee_display);
            opt_str(&mut s, &mut w, "callsiteId", &hop.callsite_id);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
            opt_anchor(&mut s, &mut w, "anchor", &hop.anchor);
        }
        "event-dispatch" => {
            req_str(&mut s, &mut w, "kind", "event-dispatch");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "eventId", &hop.event_id);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
        }
        "implicit-trigger" => {
            req_str(&mut s, &mut w, "kind", "implicit-trigger");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
            opt_anchor(&mut s, &mut w, "anchor", &hop.anchor);
        }
        "dependency-export" => {
            req_str(&mut s, &mut w, "kind", "dependency-export");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "calleeDisplay", &hop.callee_display);
            opt_str(&mut s, &mut w, "callsiteId", &hop.callsite_id);
            opt_str(&mut s, &mut w, "targetAppGuid", &hop.target_app_guid);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
            opt_anchor(&mut s, &mut w, "anchor", &hop.anchor);
        }
        "variable-typed-call" => {
            req_str(&mut s, &mut w, "kind", "variable-typed-call");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "calleeDisplay", &hop.callee_display);
            opt_str(&mut s, &mut w, "callsiteId", &hop.callsite_id);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
            opt_str(&mut s, &mut w, "receiverType", &hop.receiver_type);
            opt_anchor(&mut s, &mut w, "anchor", &hop.anchor);
        }
        "interface-dispatch" => {
            req_str(&mut s, &mut w, "kind", "interface-dispatch");
            req_str(&mut s, &mut w, "fromRoutineId", &hop.from_routine_id);
            req_str(&mut s, &mut w, "fromDisplay", &hop.from_display);
            opt_str(&mut s, &mut w, "toRoutineId", &hop.to_routine_id);
            opt_str(&mut s, &mut w, "toDisplay", &hop.to_display);
            opt_str(&mut s, &mut w, "calleeDisplay", &hop.callee_display);
            opt_str(&mut s, &mut w, "callsiteId", &hop.callsite_id);
            opt_str(&mut s, &mut w, "edgeKind", &hop.edge_kind);
            opt_str(&mut s, &mut w, "interfaceName", &hop.interface_name);
            if let Some(cc) = hop.candidate_count {
                json_key_into(&mut s, &mut w, "candidateCount");
                let _ = write!(s, "{cc}");
            }
            opt_anchor(&mut s, &mut w, "anchor", &hop.anchor);
        }
        _ => {}
    }
    s.push('}');
    s
}

fn opt_anchor(s: &mut String, written: &mut bool, key: &str, anchor: &Option<HopAnchor>) {
    if let Some(a) = anchor {
        json_key_into(s, written, key);
        // SourceAnchorContract literal order: sourceKind, file, line, column (line/column
        // optional). normalizeAnchorPath produces { sourceKind:"source", file, line, column }.
        s.push('{');
        let mut iw = false;
        req_str(s, &mut iw, "sourceKind", "source");
        req_str(s, &mut iw, "file", &a.file);
        opt_num(s, &mut iw, "line", a.line);
        opt_num(s, &mut iw, "column", a.column);
        s.push('}');
    }
}

// ===========================================================================
// digest-query.ts — digestQuery driver (per-root effect build, dedupe, merge)
// + ordering-engine.ts occurrence-build slice.
// ===========================================================================

/// The terminal hop of a path (LAST terminal in hops, scanning back).
fn find_terminal(hops: &[Rc<WitnessHop>]) -> Option<&WitnessHop> {
    hops.iter()
        .rev()
        .map(|h| &**h)
        .find(|h| matches!(h, WitnessHop::Terminal { .. }))
}

/// The operation id of `p`'s terminal (the commit a COMMIT route ends at):
/// the site that names the row of a routine declared more than once
/// (`CbGraph::route_states`).
fn path_terminal_op(p: &WitnessPath) -> Option<&str> {
    match find_terminal(&p.hops) {
        Some(WitnessHop::Terminal {
            operation_id: Some(op),
            ..
        }) => Some(op.as_str()),
        _ => None,
    }
}

/// SourceAnchorContract — the evidence form. `unavailable` when no citable anchor.
#[derive(Debug, Clone)]
struct SourceAnchorContract {
    source_kind: &'static str, // "source" | "unavailable"
    file: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    excerpt: Option<String>,
}

/// `evidenceFromTerminalHop` (digest-query.ts).
fn evidence_from_terminal(terminal: Option<&WitnessHop>) -> SourceAnchorContract {
    match terminal {
        Some(WitnessHop::Terminal {
            source_file: Some(sf),
            line,
            column,
            display_text,
            ..
        }) => SourceAnchorContract {
            source_kind: "source",
            file: Some(sf.replace('\\', "/")),
            line: *line,
            column: *column,
            excerpt: Some(display_text.clone()),
        },
        _ => SourceAnchorContract {
            source_kind: "unavailable",
            file: None,
            line: None,
            column: None,
            excerpt: None,
        },
    }
}

/// `dedupeKey` (digest-query.ts).
fn dedupe_key(
    effect_type: &str,
    terminal: Option<&WitnessHop>,
    fact: &Fact,
    detail: &[(String, String)],
) -> String {
    let anchor_id = match terminal {
        Some(WitnessHop::Terminal {
            operation_id: Some(op),
            ..
        }) => format!("op:{op}"),
        Some(WitnessHop::Terminal {
            callsite_id: Some(cs),
            ..
        }) => format!("cs:{cs}"),
        Some(WitnessHop::Terminal {
            source_file: Some(sf),
            line,
            ..
        }) => {
            format!("file:{}:{}", sf, line.unwrap_or(0))
        }
        _ => format!(
            "synthetic:{}:{}:{}",
            fact.op(),
            fact.resource_kind(),
            fact.resource_id().unwrap_or_default()
        ),
    };
    let resource_id = fact.resource_id().unwrap_or_default();
    // The temp class (#69 D3): a kt and an nt fact never merge into one effect.
    let class = if is_known_temp_snap(fact) { "kt" } else { "nt" };
    format!(
        "{}|{}|{}|{}|{}|{}",
        effect_type,
        anchor_id,
        fact.resource_kind(),
        resource_id,
        detail_json(detail),
        class
    )
}

/// `JSON.stringify(Record<string,string>)` — insertion-ordered detail object.
fn detail_json(detail: &[(String, String)]) -> String {
    let mut s = String::from("{");
    for (i, (k, v)) in detail.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{}:{}", json_escape(k), json_escape(v)));
    }
    s.push('}');
    s
}

/// Identity of a fact's ENTIRE `digest_one_root` loop contribution. Two facts with
/// equal keys produce byte-identical witness outcomes, projections, dedupe keys, and
/// merge inputs — so every occurrence after the first is a provable no-op on
/// `effect_map` (the merge dedupes identical paths by hops-JSON and merges
/// temp_state/truncation idempotently). Skipping them changes nothing in the output
/// while removing the measured ~2.3× duplicate-fact cost (witness-investigation.md §3).
///
/// Fields, and why each is here (grepped every `fact.`/`fact_equivalent` use inside
/// `digest_one_root`'s call tree — see witness-investigation.md §3 and the brief):
///   - `provenance`, `witness_operation_id`, `witness_callsite_id`,
///     `witness_first_hop_operation_id` (#96 D5), `witness_first_hop_event_id`
///     (#98 D1; defensive, a subject has one fact per key), `op`, `subject` —
///     `reconstruct_witness_paths`'s direct BFS-input fields (cases A/B/C dispatch).
///   - `resource_kind`, `resource_id` — read by `reconstruct_witness_paths` (Case-C
///     reachability seeding via `direct_facts_by_op_kind`) AND by `dedupe_key`.
///   - `resource_arg_source` (serialized) — read by `fact_equivalent(d, fact)`
///     (called on the CURRENT fact as `b`, in the Case-C carrier set and its
///     terminal) — an easy field to miss because it lives OUTSIDE `extra`, but
///     it changes `fact_equivalent`'s result and therefore the witness.
///   - `extra` (serialized) — carries `dispatch`'s `objectType` and `http`'s `method` (also read
///     by `fact_equivalent`) and `table`'s `temp_state` (read directly in the loop for
///     the physical-write filter), plus every other extra field the (currently
///     unread-elsewhere) variants carry — over-included defensively.
///   - the three first-hop ids (`fact_first_hop`), the temp class (in `extra`) and
///     the `fact_equivalent` fields — also read by `enumerate_proofs` (#69 D3), which is why equal
///     identities still have equal witnesses.
///   - `detail` (the computed `effect_detail_of` output) — folded into `dedupe_key`'s
///     grouping key, so two facts differing only in a detail field must NOT collapse.
///
/// `confidence`/`via` are NOT included: `via` is read only for a diagnostics detail
/// string, and `confidence` is not read anywhere in `digest_one_root`'s call tree;
/// neither affects `effect_map`, and duplicate outcomes' `diagnostics`/`incomplete`
/// are NOT consumed by `digest_one_root` (only `reconstruct_witness_paths_pub`
/// forwards them, a different caller) — omitting them only lowers the dedup factor
/// if they ever start mattering, never causes incorrect output.
fn effect_fact_loop_identity(fact: &Fact, detail: &[(String, String)]) -> String {
    format!(
        "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
        fact.provenance(),
        fact.op(),
        fact.resource_kind(),
        fact.resource_id().unwrap_or(""),
        fact.witness_callsite_id().unwrap_or(""),
        fact.witness_first_hop_operation_id().unwrap_or(""),
        fact.witness_first_hop_event_id().unwrap_or(""),
        fact.witness_operation_id().unwrap_or(""),
        fact.subject(),
        serde_json::to_string(&fact.resource_arg_source()).unwrap_or_default(),
        serde_json::to_string(&fact.extra()).unwrap_or_default(),
        detail_json(detail),
    )
}

/// `buildCanonicalOccurrenceKey` (ordering-engine.ts) — link-signature from viaPaths[0].
fn build_canonical_key(
    root_routine_id: &str,
    via_paths: &[Vec<QueryWitnessHop>],
    terminal_evidence_kind: &str,
    terminal_evidence_id: &str,
    effect_type: &str,
) -> (String, String) {
    let mut link_signature = String::new();
    if let Some(first_path) = via_paths.first()
        && !first_path.is_empty()
    {
        let segments: Vec<String> = first_path
            .iter()
            .map(|hop| {
                // QueryWitnessHop has NO edgeId → "". Trailing slot also "".
                // #96: an implicit-trigger hop has no call site; its firing
                // operation fills the site slot, so two trigger-first effects
                // that differ only in the op keep distinct occurrence keys.
                format!(
                    "{}>{}@{}/{}//",
                    hop.from_routine_id,
                    hop.to_routine_id.as_deref().unwrap_or_default(),
                    hop.callsite_id
                        .as_deref()
                        .or(hop.operation_id.as_deref())
                        .unwrap_or_default(),
                    hop.kind
                )
            })
            .collect();
        link_signature = segments.join(",");
    }

    let canonical_key = [
        root_routine_id,
        link_signature.as_str(),
        terminal_evidence_kind,
        terminal_evidence_id,
        effect_type,
    ]
    .join("|");

    (canonical_key, link_signature)
}

/// `buildOccurrenceIdFromKey` (ordering-engine.ts) — ordinal 0 in practice.
fn occurrence_id_from_key(canonical_key: &str, ordinal: u32) -> String {
    let raw = if ordinal == 0 {
        canonical_key.to_string()
    } else {
        format!("{canonical_key}#{ordinal}")
    };
    sha256_hex(&raw)[..16].to_string()
}

// ---------------------------------------------------------------------------
// Result types (the R4-F golden shape).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DigestEffectResult {
    pub effect_type: String,
    /// Rule B (spec §14.3.5): a grouped boundary effect. Not serialized (its
    /// `detail.boundary` shows it); the ordering engine never grades it.
    pub boundary_group: bool,
    pub detail: Vec<(String, String)>,
    pub provenance: &'static str,
    pub evidence: ProjectedEvidence,
    pub evidence_operation_id: Option<String>,
    pub evidence_callsite_id: Option<String>,
    pub via_paths: Vec<Vec<ProjectedHop>>,
    pub via_paths_truncated: bool,
    /// Effect conditionality, computed PER-PATH from each raw witness path's OWN
    /// terminal hop (digest-query.ts computePathConditionality), folded with
    /// effectConditionality across all pre-capping paths. (#8 — was previously
    /// recomputed downstream from the effect-level shortest-path terminal only.)
    pub conditionality: crate::engine::l5::conditionality::EffectConditionality,
    pub fact_id: String,
    /// The originating CapabilityFact's subject stable id — used for the
    /// evidence-unavailable diagnostic's `factSubject` field.
    pub fact_subject: String,
    pub canonical_key: String,
    pub link_signature: String,
    /// Sort key fields (evidence.file, evidence.line) — for the effects sort.
    sort_file: String,
    sort_line: u32,
    /// S4-internal (NOT serialized in the digest-effects golden): tempState fed to
    /// the ordering engine's physical-write filter.
    pub temp_state: Option<SnapTempState>,
    /// The originating operation ids of every fact merged into this effect
    /// (sorted, distinct). The CLI joins them to the L4 db-effect store to
    /// report `detail.tempState` (#65) — the same store `query effects` reads —
    /// filtered to the class of `temp_state` above (#69 D4).
    pub origin_operation_ids: Vec<String>,
    /// S4: per-effect scoped guarantees (attached by `compute_ordering`).
    pub scoped_guarantees: Vec<crate::engine::l5::ordering_engine::ScopedGuarantee>,
    /// A boundary group's full `(resource id, display)` set, in resource-id
    /// order (#160 step 9 D2 (6)): `detail` lists at most 10, prove matches
    /// every member. Not serialized; empty off a group.
    pub group_resources: Vec<(String, String)>,
    /// G33: per group resource, its facts' originating operations (`None`
    /// when one fact names none). Not serialized; empty off a group.
    pub group_resource_ops: Vec<(String, Option<Vec<String>>)>,
    /// ENG-1026: the group resources (tables) it writes on no record known to be stored, with the
    /// distinct states of those records in the root's frame. Not serialized; empty off a group.
    pub group_open_states: Vec<(String, Vec<Option<SnapTempState>>)>,
    /// G33: the group resources the root cannot reach once literal and table
    /// arguments are followed ([`crate::engine::l5::literal_reach`]): prove
    /// matches none of them. Set only for `prove`'s read; not serialized.
    pub dead_group_resources: Vec<String>,
    /// G35: per group resource, one example path inside the dependency
    /// ([`crate::engine::l5::group_path`]). Set only for `prove`'s read; not
    /// serialized.
    pub group_resource_paths: Vec<(String, crate::engine::l5::group_path::GroupPathOutcome)>,
    /// W2-6 (2f, design §3.4.2): a resource-less group's (COMMIT, HTTP, UI,
    /// …) terminal witness through its crossing: a live state owning a
    /// direct fact of the group's type, or why there is none. `None` off
    /// such a group. Set by the literal pass; not serialized.
    pub group_terminal_path: Option<crate::engine::l5::group_path::GroupPathOutcome>,
    /// Final CDO output review, item 2 (design §3.4.2): an own write row
    /// whose listed paths (`via_paths`) all cannot run under literal
    /// arguments, or that came with none: its witness from the root's
    /// guarded search, or why there is none. `None` when `via_paths` keeps a
    /// path, and off own write rows. Set by the literal pass; not serialized.
    pub own_path: Option<crate::engine::l5::group_path::GroupPathOutcome>,
    /// W2-0c (design §3.3.1): per group resource, whether the group's
    /// crossing reaches it from its own entry states. A `Disproved` one is
    /// also in `dead_group_resources` (the refined membership drops it;
    /// `group_resources` stays the raw membership). Set only for `prove`'s
    /// read; not serialized.
    pub group_resource_status: Vec<(String, crate::engine::l5::literal_reach::ResourceStatus)>,
    /// G23: the root cannot reach the effect once literal Boolean arguments
    /// are followed ([`crate::engine::l5::literal_reach`]). Set only for
    /// `prove`'s read; not serialized.
    pub literal_unreachable: bool,
    /// MCP output wave 2 (W2-0a, design §3.3): a boundary group's crossing,
    /// its typed edge set, targets and sites. `None` off a group. Read-side
    /// only: not serialized, and no R4-F projection reads it.
    pub crossing: Option<Arc<Crossing>>,
    /// r3 E2: the loaded-subscriber assumptions `literal_unreachable` rests
    /// on, and the listed witness route's guards
    /// ([`crate::engine::l5::literal_reach::FlowNotes`]). Set only for
    /// `prove`'s read.
    pub(crate) flow_notes: Option<Box<crate::engine::l5::literal_reach::FlowNotes>>,
}

impl DigestEffectResult {
    /// ENG-762: a row that is one site, only to be ruled by the traps on its routes
    /// (`digest_cli::judge_traps`); never listed.
    pub(crate) fn at_site(effect_type: &str, resource: Option<&str>, site: &str) -> Self {
        DigestEffectResult {
            effect_type: effect_type.to_string(),
            boundary_group: false,
            detail: resource
                .map(|r| ("resourceId".to_string(), r.to_string()))
                .into_iter()
                .collect(),
            provenance: "transitive",
            evidence: ProjectedEvidence {
                source_kind: "unavailable",
                file: None,
                line: None,
                column: None,
                excerpt: None,
            },
            evidence_operation_id: None,
            evidence_callsite_id: Some(site.to_string()),
            via_paths: Vec::new(),
            via_paths_truncated: false,
            conditionality: crate::engine::l5::conditionality::UNKNOWN,
            fact_id: String::new(),
            fact_subject: String::new(),
            canonical_key: String::new(),
            link_signature: String::new(),
            sort_file: String::new(),
            sort_line: 0,
            temp_state: None,
            origin_operation_ids: Vec::new(),
            scoped_guarantees: Vec::new(),
            group_resources: Vec::new(),
            group_resource_ops: Vec::new(),
            group_open_states: Vec::new(),
            dead_group_resources: Vec::new(),
            group_resource_paths: Vec::new(),
            group_terminal_path: None,
            own_path: None,
            group_resource_status: Vec::new(),
            literal_unreachable: false,
            crossing: None,
            flow_notes: None,
        }
    }
}

/// ENG-762: the resource name and the position of the direct fact `fact` (an index of
/// `capability_facts`), as a conditional row states them.
pub(crate) fn place_of_fact(
    fact: usize,
    idx: &FingerprintIndexes<'_>,
) -> (Option<String>, Option<HopAnchor>) {
    let f = &idx.capability_facts[fact];
    let at = match &terminal_hop_from_fact(f, idx) {
        WitnessHop::Terminal {
            source_file,
            line,
            column,
            ..
        } => hop_anchor(source_file, *line, *column),
        _ => None,
    };
    (resource_display_of(f, &idx.stable_id_to_display), at)
}

/// ENG-762: whether `root`'s arms do what the table fact `f` does, by the fold's own rows
/// (those code does too included): a write they do only to temporary records is no write.
/// Any other fact, and any fact in a tree that states no rows, holds.
pub(crate) fn held_by_arms(snap: &CapabilitySnapshot, root: &str, f: &Fact) -> bool {
    let (Some(set), "table", Some(t)) = (
        snap.configured.conditional(root),
        f.resource_kind(),
        f.resource_id(),
    ) else {
        return true;
    };
    std::iter::once(set)
        .chain(set.also_code.as_deref())
        .any(|s| match f.op() {
            "read" => s.reads.iter().any(|r| r == t),
            op => s.writes.get(t).is_some_and(|ops| ops.contains(&op)),
        })
}

#[derive(Debug, Clone)]
pub struct ProjectedEvidence {
    pub source_kind: &'static str,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub excerpt: Option<String>,
}

/// A projected hop carried into the result (already V8-field-ordered on serialize).
#[derive(Debug, Clone)]
pub struct ProjectedHop {
    pub inner: QueryWitnessHop,
}

/// ENG-762 stage (d): one effect a root may have ONLY through a configured dispatch (its
/// `TreeConfigured::rows` set, the derived store's `conditional_*_of`, already subtracted
/// from its code row at effect identity; after the literal pass also the subtracted effects
/// whose code rows it ruled out, [`promote_conditional`]). Never a code row (F1): it is kept apart from
/// `effects`, and a reader may only weaken an answer with it.
#[derive(Debug, Clone)]
pub struct ConditionalEffect {
    /// `DB_INSERT`, `DB_MODIFY`, `DB_DELETE`, `DB_READ`, `EVENT_PUBLISH`, `COMMIT`, `HTTP`,
    /// `FILE`, or (stage e) a `cone_derived::KIND_TYPES` type (UI, errors, ...).
    pub effect_type: &'static str,
    /// The table or event id, or `checked-run` for a checked run's own commit (as its code
    /// row's `detail.resourceId`); `None` for every resource-less type.
    pub resource_id: Option<String>,
    /// Stage (e): the table's or event's name, as a code row's `resourceDisplay` (prove
    /// matches a question's name on it); `None` when not known.
    pub resource_display: Option<String>,
    /// F4: the root's code path to a dispatcher, the configured edge, then the target's code
    /// path to a direct fact that is the effect (or, for a dispatcher's own fact in an arm
    /// body, the code path to the dispatcher alone), projected. Not cut at rule B's
    /// boundary: the configured edge, inside the dependency, is what the witness shows. Empty
    /// when no witness was found. Shared: every answer copies the entry out of the store.
    pub via: Arc<[QueryWitnessHop]>,
    /// The index in `via` of the configured edge; `None` for a dispatcher's own fact, or
    /// when no witness was found.
    pub configured_hop: Option<usize>,
    /// The dispatcher the witness goes through (stable id); `None` when none was found.
    pub dispatcher: Option<String>,
    /// The fact's own anchor (its operation or call site); `None` when no witness was found.
    pub evidence: Option<HopAnchor>,
}

impl ConditionalEffect {
    /// The witness as a code row's path.
    #[must_use]
    pub fn hops(&self) -> Vec<ProjectedHop> {
        self.via
            .iter()
            .map(|h| ProjectedHop { inner: h.clone() })
            .collect()
    }

    /// The row every document's `conditional` list holds (stage f); `hops`: the witness in
    /// the document's own hop shape. `configuredHop` is the index in it of the configured call.
    /// A key with no value is left out; lines are 1-based.
    #[must_use]
    pub fn json(&self, hops: Vec<serde_json::Value>) -> serde_json::Value {
        let mut v = serde_json::json!({"type": self.effect_type});
        if let Some(id) = &self.resource_id {
            v["resourceId"] = id.as_str().into();
        }
        if let Some(d) = &self.resource_display {
            v["resourceDisplay"] = d.as_str().into();
        }
        if let Some(d) = &self.dispatcher {
            v["dispatcher"] = d.as_str().into();
            v["path"] = serde_json::json!({ "hops": hops });
        }
        if let Some(i) = self.configured_hop {
            v["configuredHop"] = i.into();
        }
        if let Some(a) = &self.evidence {
            v["evidence"] = serde_json::json!({"file": a.file});
            if let Some(l) = a.line {
                v["evidence"]["line"] = crate::engine::line_base::shown(l).into();
            }
        }
        v
    }
}

/// ENG-762 stage (e): the literal pass's last step over `entry`: each effect that the root's
/// arms AND its code hold (`ConditionalSet::also_code`) becomes a conditional row, with its
/// witness, when the pass ruled every code row of it out (no literal route runs it, or a trap
/// catches it on every code route); otherwise the code row answers and it is dropped, but for
/// the error an arm's commit may be ([`commit_error_of_arms`]). So
/// prove, digest and explain read one final list: subtracted before the pass alone, such an
/// effect was in neither class, a false `no`. `escapes`: the error types caught on every code
/// route but not through an arm; each is conditional, also when no arm holds an error of its
/// own.
///
/// A code row ruled out only under the loaded-subscribers assumption (`FlowNotes::assumed`)
/// still counts in prove's strict world (`prove::ruled_out`). Its effect is then in both
/// lists: the code row answers there, and the conditional row can only block a `no`, never
/// give one.
///
/// An effect with no code row in the entry (a commit that `[CommitBehavior]` suppresses on
/// every code route) is promoted too: no code row answers for it. Reads are the exception:
/// their rows exist only under `--include-reads`, so a read needs a ruled-out row.
/// `writes`: code's single writes (ENG-1104); `None`: not known.
pub(crate) fn promote_conditional<'t>(
    entry: &mut DigestEntryResult,
    escapes: &[String],
    writes: Option<&crate::engine::l5::literal_reach::WritesRun>,
    snap: &'t CapabilitySnapshot,
    idx: &std::sync::OnceLock<FingerprintIndexes<'t>>,
) {
    use crate::engine::l4::capability_cone::{CALL_MAY_RAISE, RUN_COMMIT};
    use crate::engine::l4::cone_derived::{
        KIND_TYPES, MAY_COMMIT, RUN_COMMITS, TOUCHES_FILE, TOUCHES_HTTP,
    };
    let none = crate::engine::l5::snapshot::ConditionalSet::default();
    let also = snap
        .configured
        .conditional(&entry.routine_id)
        .and_then(|s| s.also_code.as_deref())
        .unwrap_or(&none);
    let some_in_code = std::cell::Cell::new(false);
    let stored_in_code = |ty: &str, table: &str| {
        let of = writes.and_then(|w| w.get(table));
        of.is_some_and(|of| of.iter().any(|(t, i)| *t == ty && i.is_none()))
    };
    // The entry's code rows of one effect: (any row, any that still answers).
    let rows = |ty: &str, resource: Option<&str>| -> (bool, bool) {
        let mut found = (false, false);
        for e in entry.effects.iter().filter(|e| e.effect_type == ty) {
            let detail = e
                .detail
                .iter()
                .find(|(k, _)| k == "resourceId")
                .map(|(_, v)| v.as_str());
            let (same, dead) = match resource {
                // A checked run's own commit is an effect of its own (`RUN_COMMITS`).
                None => (ty != "COMMIT" || detail != Some(RUN_COMMIT), false),
                // The class holds physical table effects only.
                Some(_) if is_known_temp_state(e.temp_state.as_ref()) => (false, false),
                // ENG-1104: nor a write made only on a caller's record, which may be temporary; the
                // fold leaves it out too (`x_physical_writes`). The row's state may hide a stored
                // record's write, so the single writes say it.
                Some(r)
                    if ty != "DB_READ"
                        && matches!(
                            e.temp_state,
                            Some(SnapTempState::ParameterDependent { .. })
                        )
                        && !stored_in_code(ty, r) =>
                {
                    (false, false)
                }
                Some(r) if e.boundary_group => (
                    e.group_resources.iter().any(|(id, _)| id == r),
                    e.dead_group_resources.iter().any(|id| id == r),
                ),
                Some(r) => (detail == Some(r), false),
            };
            if same {
                let caught = matches!(
                    e.flow_notes.as_ref().and_then(|n| n.trap.as_ref()),
                    Some(crate::engine::l5::literal_reach::TrapVerdict::Caught(_))
                );
                found.0 = true;
                let live = !dead && !e.literal_unreachable && !caught;
                // ENG-345: an error raised for some values only answers for no error known to
                // be raised.
                let some = detail == Some(CALL_MAY_RAISE);
                some_in_code.set(some_in_code.get() || live && some);
                found.1 |= live && !some;
            }
        }
        found
    };
    let ruled_out = |ty: &str, resource: Option<&str>| !rows(ty, resource).1;
    let mut promoted = crate::engine::l5::snapshot::ConditionalSet::default();
    for (t, ops) in &also.writes {
        let ops: Vec<&'static str> = ops
            .iter()
            .copied()
            .filter(|op| ruled_out(map_op(op).unwrap_or("DB_WRITE"), Some(t)))
            .collect();
        if !ops.is_empty() {
            promoted.writes.insert(t.clone(), ops);
        }
    }
    promoted.reads = also
        .reads
        .iter()
        .filter(|t| rows("DB_READ", Some(t)) == (true, false))
        .cloned()
        .collect();
    promoted.events = also
        .events
        .iter()
        .filter(|e| ruled_out("EVENT_PUBLISH", Some(e)))
        .cloned()
        .collect();
    for (bit, ty) in [
        (MAY_COMMIT, "COMMIT"),
        (TOUCHES_HTTP, "HTTP"),
        (TOUCHES_FILE, "FILE"),
    ] {
        if also.flags & bit != 0 && ruled_out(ty, None) {
            promoted.flags |= bit;
        }
    }
    if also.kinds & RUN_COMMITS != 0 && ruled_out("COMMIT", Some(RUN_COMMIT)) {
        promoted.kinds |= RUN_COMMITS;
    }
    for (i, &ty) in KIND_TYPES.iter().enumerate() {
        let held = also.kinds & (1 << i) != 0 || escapes.iter().any(|e| e == ty);
        // Listed once: the fold's own conditional row of the type may be there already.
        if held && ruled_out(ty, None) && !entry.conditional.iter().any(|c| c.effect_type == ty) {
            promoted.kinds |= 1 << i;
        }
    }
    // ENG-1323: a commit that code answers for says nothing of the error the arms' one may be. A
    // promoted commit brings that row itself.
    let error = also.flags & MAY_COMMIT & !promoted.flags != 0
        && !snap.commit_scopes.may_raise().is_empty();
    if promoted == Default::default() && !error {
        return;
    }
    let idx = idx.get_or_init(|| build_fingerprint_indexes(snap));
    let mut more = conditional_effects(snap, &entry.routine_id, &promoted, idx);
    // The arms' one is no news where the code has one too.
    more.retain(|c| !some_in_code.get() || c.resource_id.as_deref() != Some(CALL_MAY_RAISE));
    if error {
        more.extend(commit_error_of_arms(snap, &entry.routine_id, idx));
    }
    entry.conditional.extend(more);
}

/// ENG-1323: the error that a `Commit()` of `rid`'s arms may be under `[CommitBehavior(Error)]`,
/// where code commits too: the set names the commit as one of both, so no row of its own holds it.
fn commit_error_of_arms(
    snap: &CapabilitySnapshot,
    rid: &str,
    idx: &FingerprintIndexes,
) -> Option<ConditionalEffect> {
    let commit = crate::engine::l5::snapshot::ConditionalSet {
        flags: crate::engine::l4::cone_derived::MAY_COMMIT,
        ..Default::default()
    };
    conditional_effects(snap, rid, &commit, idx)
        .into_iter()
        .find(|c| c.effect_type == "ERROR_IMPLICIT")
}

/// ENG-762 stage (f): the conditional effects of each of `roots` that has any, by root, as
/// the tree states them (no literal pass ran: `fingerprint` has none). Nothing is indexed
/// when no root reaches a configured dispatcher.
pub(crate) fn conditional_by_root<'r>(
    snap: &CapabilitySnapshot,
    roots: impl Iterator<Item = &'r str>,
) -> HashMap<&'r str, Vec<ConditionalEffect>> {
    let sets: Vec<_> = roots
        .filter_map(|r| snap.configured.conditional(r).map(|s| (r, s)))
        .collect();
    if sets.is_empty() {
        return HashMap::new();
    }
    let idx = build_fingerprint_indexes(snap);
    sets.into_iter()
        .map(|(r, set)| {
            let mut rows = conditional_effects(snap, r, set, &idx);
            rows.extend(known_error_by_arms_only(snap, r, set, &idx));
            let also = set.also_code.as_deref().map_or(0, |a| a.flags);
            if also & crate::engine::l4::cone_derived::MAY_COMMIT != 0
                && !snap.commit_scopes.may_raise().is_empty()
            {
                rows.extend(commit_error_of_arms(snap, r, &idx));
            }
            (r, rows)
        })
        .collect()
}

/// ENG-345: the arms' error known to be raised, where every such error of the code is raised for
/// some values only: the set, kept by type, holds the two as one ([`promote_conditional`] does
/// this for the entries a literal pass rules).
fn known_error_by_arms_only(
    snap: &CapabilitySnapshot,
    rid: &str,
    set: &crate::engine::l5::snapshot::ConditionalSet,
    idx: &FingerprintIndexes,
) -> Option<ConditionalEffect> {
    use crate::engine::l4::{capability_cone::CALL_MAY_RAISE, cone_derived::KIND_TYPES};
    let is_error = |ty: Option<&str>| ty == Some("ERROR_IMPLICIT");
    let bit = 1 << KIND_TYPES.iter().position(|t| is_error(Some(t)))?;
    let both = set.also_code.as_deref().is_some_and(|a| a.kinds & bit != 0);
    let mut code = idx.facts_by_routine.get(rid).into_iter().flatten();
    if !both || code.any(|f| is_error(effect_type_of(f)) && f.resource_id() != Some(CALL_MAY_RAISE))
    {
        return None;
    }
    let only = crate::engine::l5::snapshot::ConditionalSet {
        kinds: bit,
        ..Default::default()
    };
    let row = conditional_effects(snap, rid, &only, idx).pop()?;
    (row.resource_id.as_deref() != Some(CALL_MAY_RAISE)).then_some(row)
}

/// ENG-762 stage (d): `rid`'s conditional effects ([`ConditionalEffect`]), one per row of its
/// conditional set (each write op, read, event, commit / HTTP / file flag), each with its
/// witness (F4): the shortest path, by one breadth-first walk over (routine, crossed) states
/// from `rid`, where a code edge keeps `crossed` and a configured edge sets it, to the first
/// state that holds the effect: a crossed state's code direct fact, or any state's configured
/// direct fact (a dispatcher's arm body). The set itself is the fold's; this only finds where.
fn conditional_effects(
    snap: &CapabilitySnapshot,
    rid: &str,
    set: &crate::engine::l5::snapshot::ConditionalSet,
    idx: &FingerprintIndexes,
) -> Vec<ConditionalEffect> {
    use crate::engine::l4::capability_cone::RUN_COMMIT;
    use crate::engine::l4::cone_derived::{
        KIND_TYPES, MAY_COMMIT, RUN_COMMITS, TOUCHES_FILE, TOUCHES_HTTP, UNRESOLVED_READS,
        UNRESOLVED_WRITE_KINDS,
    };
    type Matcher = Box<dyn Fn(&Fact) -> bool>;
    let table = |op: &'static str, table: &str| -> Matcher {
        let table = table.to_string();
        Box::new(move |f: &Fact| {
            f.op() == op
                && f.resource_kind() == "table"
                && f.resource_id() == Some(table.as_str())
                && !f.is_known_temp()
        })
    };
    let mut rows: Vec<(&'static str, Option<String>, Matcher)> = Vec::new();
    for (t, ops) in &set.writes {
        for &op in ops {
            let ty = map_op(op).unwrap_or("DB_WRITE");
            rows.push((ty, Some(t.clone()), table(op, t)));
        }
    }
    for t in &set.reads {
        rows.push(("DB_READ", Some(t.clone()), table("read", t)));
    }
    if set.kinds & UNRESOLVED_READS != 0 {
        rows.push((
            "DB_READ",
            None,
            Box::new(|f: &Fact| {
                f.op() == "read"
                    && f.resource_kind() == "table"
                    && f.resource_id().is_none()
                    && !f.is_known_temp()
            }),
        ));
    }
    for e in &set.events {
        let e2 = e.clone();
        rows.push((
            "EVENT_PUBLISH",
            Some(e.clone()),
            Box::new(move |f: &Fact| {
                f.op() == "publish"
                    && f.resource_kind() == "event"
                    && f.resource_id() == Some(e2.as_str())
            }),
        ));
    }
    // A `Commit()`, and a checked run's own commit, named as its code row is.
    for (held, run) in [
        (set.flags & MAY_COMMIT != 0, false),
        (set.kinds & RUN_COMMITS != 0, true),
    ] {
        if held {
            rows.push((
                "COMMIT",
                run.then(|| RUN_COMMIT.to_string()),
                Box::new(move |f: &Fact| {
                    f.op() == "commit"
                        && f.resource_kind() == "transaction"
                        && (f.resource_id() == Some(RUN_COMMIT)) == run
                }),
            ));
        }
    }
    // sol r2 #1: a `[CommitBehavior(Error)]` on a route may turn the arm's `Commit()` into an
    // error, as it splits a code row. Kept below only when the walk from `rid` (the arms'
    // routes included) meets a routine that declares a behavior other than `Ignore`, which raises
    // no error, or a namesake of one (`CommitScopes::may_raise`): one anywhere on them may apply,
    // so the row may over-claim (it only ever blocks a `no`).
    let may_raise = snap.commit_scopes.may_raise();
    let commit_error_row =
        (set.flags & MAY_COMMIT != 0 && !may_raise.is_empty()).then_some(rows.len());
    if commit_error_row.is_some() {
        rows.push((
            "ERROR_IMPLICIT",
            None,
            Box::new(|f: &Fact| {
                f.op() == "commit"
                    && f.resource_kind() == "transaction"
                    && f.resource_id() != Some(RUN_COMMIT)
            }),
        ));
    }
    for (bit, kind, ty) in [
        (TOUCHES_HTTP, "http", "HTTP"),
        (TOUCHES_FILE, "file", "FILE"),
    ] {
        if set.flags & bit != 0 {
            rows.push((
                ty,
                None,
                Box::new(move |f: &Fact| f.resource_kind() == kind),
            ));
        }
    }
    // Stage (e): UI, errors, isolated storage, background tasks, telemetry, by type.
    for (i, &ty) in KIND_TYPES.iter().enumerate() {
        if set.kinds & (1 << i) != 0 {
            // A write of this class names no table; the named ones are the rows above.
            let no_table = UNRESOLVED_WRITE_KINDS.contains(&ty);
            rows.push((
                ty,
                None,
                Box::new(move |f: &Fact| {
                    effect_type_of(f) == Some(ty) && !(no_table && f.resource_id().is_some())
                }),
            ));
        }
    }
    if rows.is_empty() {
        return Vec::new();
    }

    // One walk: every (routine, crossed) state reached, in breadth-first order, with its
    // parent state and the edge from it.
    type State<'s> = (&'s str, bool);
    let mut parent: FxHashMap<State<'_>, Option<(State<'_>, &SnapshotGraphEdge)>> =
        FxHashMap::default();
    let mut order: Vec<State<'_>> = Vec::new();
    let start: State<'_> = (rid, false);
    parent.insert(start, None);
    order.push(start);
    let mut k = 0;
    while k < order.len() {
        let (u, crossed) = order[k];
        k += 1;
        let code = idx.outgoing_edges.get(u).into_iter().flatten();
        let cfg = idx.configured_out.get(u).into_iter().flatten();
        for (e, next_crossed) in code.map(|e| (*e, crossed)).chain(cfg.map(|e| (*e, true))) {
            if !edge_has_hop(e) {
                continue;
            }
            let Some(to) = edge_to(e) else {
                continue;
            };
            let s = (to, next_crossed);
            if let std::collections::hash_map::Entry::Vacant(v) = parent.entry(s) {
                v.insert(Some(((u, crossed), e)));
                order.push(s);
            }
        }
    }
    if let Some(i) = commit_error_row
        && !order.iter().any(|&(r, _)| may_raise.contains(r))
    {
        drop(rows.remove(i));
    }

    let root_display = idx
        .routine_display_by_id
        .get(rid)
        .map_or(rid, String::as_str);
    // Each row's fact: the first that matches it in `order`, a state's code facts before its
    // arms'. One pass over the facts, not one per row: a row with a resource matches only a fact
    // of that resource, so it is looked up by it.
    let mut found: Vec<Option<(State<'_>, &Fact)>> = vec![None; rows.len()];
    let mut by_resource: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    let mut no_resource: Vec<usize> = Vec::new();
    for (i, (_, resource, _)) in rows.iter().enumerate() {
        match resource {
            Some(r) => by_resource.entry(r).or_default().push(i),
            None => no_resource.push(i),
        }
    }
    let some_values =
        |f: &Fact| f.resource_id() == Some(crate::engine::l4::capability_cone::CALL_MAY_RAISE);
    let mut left = rows.len();
    'states: for &(u, crossed) in &order {
        let code = crossed.then(|| idx.direct_facts_by_routine.get(u));
        let own = idx.configured_direct.get(u);
        for &f in code.flatten().into_iter().chain(own).flatten() {
            let keyed = f.resource_id().and_then(|r| by_resource.get(r));
            for &i in keyed.into_iter().flatten().chain(&no_resource) {
                // ENG-345: an error raised for some values only stands until one known to be
                // raised is found.
                if found[i].is_none_or(|(_, g)| some_values(g) && !some_values(f)) && rows[i].2(f) {
                    found[i] = Some(((u, crossed), f));
                    left -= usize::from(!some_values(f));
                }
            }
            if left == 0 {
                break 'states;
            }
        }
    }
    rows.into_iter()
        .zip(found)
        .map(|((effect_type, resource_id, _), found)| {
            let resource_display = resource_id.as_deref().and_then(|r| {
                let kind = if effect_type == "EVENT_PUBLISH" {
                    "event"
                } else {
                    "table"
                };
                resource_display_by(kind, r, &idx.stable_id_to_display)
            });
            let mut out = ConditionalEffect {
                effect_type,
                resource_id,
                resource_display,
                via: Default::default(),
                configured_hop: None,
                dispatcher: None,
                evidence: None,
            };
            let Some((end, fact)) = found else {
                return out;
            };
            if some_values(fact) {
                out.resource_id = fact.resource_id().map(str::to_string);
                out.resource_display = Some("for some values".to_string());
            }
            let mut edges: Vec<&SnapshotGraphEdge> = Vec::new();
            let mut cur = end;
            while let Some(Some((p, e))) = parent.get(&cur) {
                edges.push(*e);
                cur = *p;
            }
            edges.reverse();
            // The first configured edge on the path: where it leaves code.
            out.configured_hop = edges.iter().position(|e| {
                idx.configured_out
                    .get(edge_from(e))
                    .is_some_and(|l| l.iter().any(|c| std::ptr::eq(*c, *e)))
            });
            out.dispatcher = Some(match out.configured_hop {
                Some(i) => edge_from(edges[i]).to_string(),
                None => fact.subject().to_string(),
            });
            let mut hops: Vec<Rc<WitnessHop>> = edges
                .iter()
                .filter_map(|e| edge_to_hop(e, idx))
                .map(Rc::new)
                .collect();
            let terminal = terminal_hop_from_fact(fact, idx);
            if let WitnessHop::Terminal {
                source_file,
                line,
                column,
                ..
            } = &terminal
            {
                out.evidence = hop_anchor(source_file, *line, *column);
            }
            hops.push(Rc::new(terminal));
            out.via = project_path(
                &WitnessPath {
                    hops,
                    ..WitnessPath::default()
                },
                rid,
                root_display,
                idx,
            )
            .into();
            out
        })
        .collect()
}

/// By (type, evidence.file ?? "", evidence.line ?? 0).
fn sort_effects(effects: &mut [DigestEffectResult]) {
    effects.sort_by(|a, b| {
        (a.effect_type.cmp(&b.effect_type))
            .then_with(|| a.sort_file.cmp(&b.sort_file))
            .then_with(|| a.sort_line.cmp(&b.sort_line))
    });
}

#[derive(Debug, Clone)]
pub struct DigestEntryResult {
    pub routine_id: String,
    pub effects: Vec<DigestEffectResult>,
    /// ENG-1303: the HTTP calls that the root's value rules out ([`method_choice`](
    /// crate::engine::l5::method_choice)), apart from what it does. The literal pass moves those that
    /// it rules out too to `effects`, as unreachable, and drops the rest. Not serialized.
    pub(crate) ruled_out: Vec<DigestEffectResult>,
    /// The [`SITE_ENUMERATED`] effect types whose site search stopped at the
    /// depth bound with a carrier possibly beyond it: their rows are not known
    /// to be every site, so a count of them is a lower bound. Sorted.
    pub partial_site_types: Vec<String>,
    /// Round-4 literal routes: the cone's unresolved call sites the literal
    /// pass rules out from this root (no route to them can run), sorted;
    /// empty before the pass. The unresolved cone leaves them out.
    pub literal_dead_sites: Vec<String>,
    /// r4 final (m02, c15): the cone's unresolved interface call sites that
    /// run from this root only with an implementation the literal arguments
    /// fix (an enum value's own implementation), sorted; empty before the
    /// pass. No open-world gap: the unresolved cone leaves them out too.
    pub literal_narrowed_sites: Vec<String>,
    /// ENG-762: the cone's unresolved call sites that no code route from this root can run and
    /// an arm's route can, sorted; empty when no configured dispatch is crossed.
    pub arm_only_sites: Vec<String>,
    /// B4/L16: the commits the root reaches that run on no route as a
    /// commit, because a `[CommitBehavior]` on every route ignores them or
    /// turns them into an error ([`crate::engine::l5::commit_scope`]).
    /// They are no COMMIT row; each is listed here with why. Sorted, each
    /// once.
    pub suppressed_commits: Vec<SuppressedCommit>,
    /// ENG-10: the root is a `[TryFunction]` that may run a write the server
    /// refuses inside a try call: its answer holds only for a caller that
    /// calls it as a statement (`traps::try_root_assumption`). Set by the
    /// literal pass; false before it.
    pub try_root_refusal: bool,
    /// ENG-762 stage (d): what the root may do only through a configured dispatch, with
    /// witnesses ([`ConditionalEffect`]); never in `effects`. Not serialized.
    pub conditional: Vec<ConditionalEffect>,
    /// ENG-762: the places only a configured dispatch reaches, of every effect. Set by the
    /// literal pass; empty before it. Not serialized.
    pub arm_places: crate::engine::l5::arm_places::ArmPlaces,
    /// ENG-345: what a `no` to `throws-error` did not check. Set by the literal pass when asked.
    /// Not serialized.
    pub(crate) not_checked: crate::engine::l5::not_checked::NotCheckedCalls,
    /// ENG-1056: whether a row may rest on a RecordRef's lost table, and once a question asked,
    /// which do. Set by the literal pass; before it, a row may. Not serialized.
    pub(crate) lost: crate::engine::l5::literal_reach::lost::LostMark,
    /// ENG-1026: the record operations a route runs, configured dispatches included. Set by the
    /// literal pass; before it, nothing is ruled out. Not serialized.
    pub(crate) ops_run: crate::engine::l5::literal_reach::OpsRun,
}

impl DigestEntryResult {
    /// ENG-1303: of the rows from `first` on, which the literal pass took over from `ruled_out`, only
    /// those that it found unreachable, each in its place.
    pub(crate) fn keep_judged(&mut self, first: usize) {
        let judged = self.effects.split_off(first);
        let own = self.effects.len();
        (self.effects).extend(judged.into_iter().filter(|e| e.literal_unreachable));
        if self.effects.len() > own {
            sort_effects(&mut self.effects);
        }
    }

    /// The site-enumerated types whose every row is one site of the root's, and all of them: the
    /// literal pass judges such a row by its site. Not one whose search stopped at the depth
    /// bound (a site may be missing).
    pub(crate) fn per_site_types(&self) -> Vec<&'static str> {
        SITE_ENUMERATED
            .iter()
            .copied()
            .filter(|t| !self.partial_site_types.iter().any(|p| p == t))
            .collect()
    }
}

/// A commit that runs on no route as a commit (B4/L16): what happens to it
/// instead, where it is and the declaration that decides it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SuppressedCommit {
    /// `Error` when some route turns it into an error, else `Ignore`.
    pub behavior: &'static str,
    /// The commit's source file and 0-based line; for a commit beyond a
    /// rule-B crossing, the crossing's.
    pub file: Option<String>,
    pub line: Option<u32>,
    /// For a commit beyond a crossing, the dependency routine it enters.
    pub beyond: Option<String>,
    /// `CommitBehavior Ignore on Codeunit "X"::Y`.
    pub reason: String,
}

/// How the `[CommitBehavior]` scope splits one part of a COMMIT fact's
/// outcome (B4/L16): the listed paths that still run it as a commit, those
/// that turn it into an error, a route found for a behavior no listed path
/// shows, and the reasons.
struct CommitSplit {
    commit_ix: Vec<usize>,
    commit_extra: Option<WitnessPath>,
    commit_twins: Vec<usize>,
    /// The commit routes that commit on one reading only (B4), or on which a
    /// declaration only MAY apply (an `#if`-only attribute, engine limits
    /// B2): the route's behaviors hold `N` and also `I` or `E`.
    uncertain: Uncertain,
    /// The error routes that error on one reading only: a route whose
    /// behaviors hold `E` and more raises the error only where the may-apply
    /// declaration does.
    error_uncertain: Uncertain,
    error_ix: Vec<usize>,
    error_extra: Option<WitnessPath>,
    /// `CommitBehavior Error on …`, when some route errors.
    error_reason: Option<String>,
    /// Set when no route runs it as a commit.
    suppressed: Option<SuppressedCommit>,
}

/// What one part of a fact's outcome contributes to one effect row: the
/// listed paths `ix`, a found route `extra`, the twins whose conditionality
/// counts (`None`: all of them), and for a commit's error row, why.
struct PartOffer {
    effect_type: &'static str,
    bnd: Option<Rc<BoundaryEnd>>,
    ix: Vec<usize>,
    extra: Option<WitnessPath>,
    twins: Option<Vec<usize>>,
    error_reason: Option<String>,
    uncertain: Uncertain,
}

/// B4: the routes of a commit row that commit on one reading only (a
/// `[CommitBehavior]` that MAY follow into a started object, a checked run
/// that may trap the commit, or a declaration only some builds have, engine
/// limits B2): listed paths (by index), the found route, the twins (by
/// index). Each counts as at least `conditional`, so such a route never
/// makes the commit `unconditional on success`.
#[derive(Default)]
struct Uncertain {
    ix: Vec<usize>,
    extra: bool,
    twins: Vec<usize>,
}

/// `c`, or `conditional` when `c` is `unconditional on success` and the
/// route commits on one reading only.
fn at_least_conditional(
    c: crate::engine::l5::conditionality::EffectConditionality,
    uncertain: bool,
) -> crate::engine::l5::conditionality::EffectConditionality {
    use crate::engine::l5::conditionality::{CONDITIONAL, UNCONDITIONAL};
    if uncertain && c == UNCONDITIONAL {
        CONDITIONAL
    } else {
        c
    }
}

/// The routine ids a raw path passes, root side first (the root not
/// included).
fn path_routines(p: &WitnessPath) -> impl Iterator<Item = &str> {
    p.hops.iter().filter_map(|h| h.routine_id())
}

/// Each hop a raw path passes as (routine id, the call site of the edge
/// that enters it), root side first: what [`CbGraph::route_states`] reads
/// (a checked `Codeunit.Run` is told by its call site).
fn path_steps(p: &WitnessPath) -> impl Iterator<Item = (&str, Option<&str>)> {
    p.hops
        .iter()
        .filter_map(|h| h.routine_id().map(|r| (r, hop_nonterminal_callsite_id(h))))
}

/// A raw path over `route` (root side first) ending on `terminal`.
fn path_over(
    route: &[&SnapshotGraphEdge],
    terminal: &WitnessHop,
    idx: &FingerprintIndexes,
) -> WitnessPath {
    let mut hops: Vec<Rc<WitnessHop>> = route
        .iter()
        .filter_map(|e| edge_to_hop(e, idx))
        .map(Rc::new)
        .collect();
    hops.push(Rc::new(terminal.clone()));
    WitnessPath {
        hops,
        alternatives: Vec::new(),
    }
}

/// Split one part (`bnd`, path indexes `ix`) of a COMMIT fact's outcome by
/// the `[CommitBehavior]` on its routes (B4/L16); `None` when every route
/// runs the commit normally (nothing changes).
///
/// - A part with no boundary ends at the commit: each listed path's
///   behaviors are its own routines', entered by its edges' steps (a
///   checked `Codeunit.Run` pins the route normal, an object run lets the
///   scope only MAY apply: [`CbGraph::route_states`]); the
///   commit's behaviors over EVERY route from the root
///   ([`CbGraph::states_at`]) decide what a listed path does not show, with
///   a route found for it ([`CbGraph::route_to`]).
/// - A boundary part ends at a rule-B crossing: each path's behaviors are its
///   prefix's composed with those of any commit the entered dependency
///   routine reaches ([`CbGraph::beyond`]).
fn split_commit_part(
    cb: &CbGraph<'_>,
    cb_root: &std::cell::OnceCell<crate::engine::l5::commit_scope::RootStates>,
    rid: &str,
    outcome: &WitnessOutcomeExt,
    bnd: Option<&BoundaryEnd>,
    ix: &[usize],
    idx: &FingerprintIndexes,
) -> Option<CommitSplit> {
    use crate::engine::l5::commit_scope::{E, N, norm, uncertain};
    if ix.is_empty() {
        return None;
    }
    // `Codeunit "X"::Y`, as prove names a routine.
    let display = |id: &str| {
        let routine = idx.routine_display_by_id.get(id).map_or(id, String::as_str);
        id.split_once(ROUTINE_ID_SEPARATOR)
            .and_then(|(object, _)| {
                let kind = object.split(':').nth(1)?;
                let name = idx.stable_id_to_display.get(object)?;
                (!name.is_empty()).then(|| {
                    crate::engine::l4::effect_query_cli::owner_qualified(
                        &crate::engine::l4::effect_query_cli::object_display(kind, name),
                        routine,
                    )
                })
            })
            .unwrap_or_else(|| routine.to_string())
    };
    let terminal = find_terminal(&outcome.paths[ix[0]].hops)?.clone();
    // Per listed path: its behaviors, and (boundary) the entered routines.
    let mut states: Vec<u8> = Vec::with_capacity(ix.len());
    let mut origin: Option<&str> = None;
    match bnd {
        None => {
            let last = path_routines(&outcome.paths[ix[0]]).last().unwrap_or(rid);
            if !cb.in_zone(last) {
                return None;
            }
            origin = Some(last);
            for &i in ix {
                let p = &outcome.paths[i];
                states.push(norm(cb.route_states(
                    rid,
                    path_steps(p),
                    path_terminal_op(p),
                )));
            }
        }
        Some(b) => {
            let crossing = idx.crossings.get(&b.id)?;
            let at_root = cb_root.get_or_init(|| cb.states_from(rid));
            for &i in ix {
                let p = &outcome.paths[i];
                let from = path_routines(p).last().unwrap_or(rid);
                let prefix = cb.route_states(rid, path_steps(p), None);
                // Each crossing edge enters by its own step: a checked run
                // pins the commits beyond, an object run lets the scope only
                // MAY follow (B4 review, finding A).
                let s = crossing
                    .edges
                    .iter()
                    .filter(|e| e.from == from)
                    .fold(0u8, |acc, e| {
                        let step = cb.step_at(e.site.guarded_id());
                        acc | cb.beyond(at_root, prefix, from, &e.to, step)
                    });
                states.push(if s == 0 { norm(prefix) } else { s });
            }
        }
    }
    let listed = states.iter().fold(0u8, |a, &s| a | s);
    let all = match origin {
        Some(o) => listed | cb.states_at(rid, o).unwrap_or(N),
        None => listed,
    };
    if all == N {
        return None;
    }
    let pick = |bit: u8| -> Vec<usize> {
        ix.iter()
            .zip(&states)
            .filter(|(_, s)| **s & bit != 0)
            .map(|(&i, _)| i)
            .collect()
    };
    let commit_ix = pick(N);
    let error_ix = pick(E);
    // A listed path that commits on one reading only (a scope that MAY
    // follow into a started object, a checked run that may trap the commit,
    // a declaration only some builds have, engine limits B2): it does not
    // make the commit unconditional. The error routes below follow the same
    // rule: one that errors on one reading only is at least conditional.
    let commit_uncertain: Vec<usize> = ix
        .iter()
        .zip(&states)
        .filter(|(_, s)| uncertain(**s))
        .map(|(&i, _)| i)
        .collect();
    // A route for a behavior no listed path shows (a part with no boundary).
    let found = |bit: u8, listed_ix: &[usize]| -> Option<WitnessPath> {
        if all & bit == 0 || !listed_ix.is_empty() {
            return None;
        }
        let o = origin?;
        cb.route_to(rid, o, bit)
            .map(|route| path_over(&route, &terminal, idx))
    };
    let commit_extra = found(N, &commit_ix);
    let extra_uncertain = commit_extra
        .as_ref()
        .is_some_and(|p| uncertain(cb.route_states(rid, path_steps(p), path_terminal_op(p))));
    let error_extra = found(E, &error_ix);
    // An error route that errors on one reading only.
    let errs_maybe = |s: u8| s & E != 0 && s != E;
    // The error row counts no twins (its offer selects none), so a twin
    // never makes it `unconditional`; its listed paths and found route are
    // each at least `conditional` when they error on one reading only.
    let error_uncertain = Uncertain {
        ix: ix
            .iter()
            .zip(&states)
            .filter(|(_, s)| errs_maybe(**s))
            .map(|(&i, _)| i)
            .collect(),
        extra: error_extra.as_ref().is_some_and(|p| {
            errs_maybe(norm(cb.route_states(
                rid,
                path_steps(p),
                path_terminal_op(p),
            )))
        }),
        twins: Vec::new(),
    };
    // Twins (equal projection: the same hops, so the same steps; only the
    // terminal differs) follow their path.
    let twin_states: Vec<u8> = outcome
        .twins
        .iter()
        .map(|t| norm(cb.route_states(rid, path_steps(t), path_terminal_op(t))))
        .collect();
    let commit_twins: Vec<usize> = (0..outcome.twins.len())
        .filter(|&t| twin_states[t] & N != 0)
        .collect();
    let twins_uncertain: Vec<usize> = (0..outcome.twins.len())
        .filter(|&t| uncertain(twin_states[t]))
        .collect();
    // Why: the declaring routine on a route of that behavior — a listed
    // path's, else the found route's, else (boundary) one beyond it.
    let why = |bit: u8| -> Option<String> {
        let reason_on = |nodes: &[&str]| {
            cb.cause(nodes.iter().copied(), bit)
                .map(|(id, d)| d.reason_for(bit, &display(id)))
        };
        let listed = ix
            .iter()
            .zip(&states)
            .find(|(_, s)| **s & bit != 0)
            .map(|(&i, _)| &outcome.paths[i])
            .or(if bit == E { error_extra.as_ref() } else { None });
        let Some(p) = listed else {
            // No listed path of that behavior: a route from the root.
            let route = cb.route_to(rid, origin?, bit)?;
            let nodes: Vec<&str> = std::iter::once(rid)
                .chain(route.iter().filter_map(|x| edge_to(x)))
                .collect();
            return reason_on(&nodes);
        };
        let nodes: Vec<&str> = std::iter::once(rid).chain(path_routines(p)).collect();
        if let Some(r) = reason_on(&nodes) {
            return Some(r);
        }
        // Beyond a crossing: a route from the routine it enters.
        let crossing = bnd.and_then(|b| idx.crossings.get(&b.id))?;
        let from = *nodes.last()?;
        let prefix = cb.route_states(rid, path_steps(p), None);
        for e in crossing.edges.iter().filter(|e| e.from == from) {
            let start = cb.entered(prefix, cb.step_at(e.site.guarded_id()), &e.to);
            if let Some(route) = cb.route_beyond(&e.to, start, bit) {
                let beyond: Vec<&str> = std::iter::once(e.to.as_str())
                    .chain(route.iter().filter_map(|x| edge_to(x)))
                    .collect();
                if let Some(r) = reason_on(&beyond) {
                    return Some(r);
                }
            }
        }
        None
    };
    let error_reason = (all & E != 0).then(|| why(E)).flatten();
    let suppressed = (all & N == 0).then(|| {
        let behavior = if all & E != 0 { "Error" } else { "Ignore" };
        let bit = if all & E != 0 {
            E
        } else {
            crate::engine::l5::commit_scope::I
        };
        let (file, line) = match &terminal {
            WitnessHop::Terminal {
                source_file, line, ..
            } => (source_file.clone(), *line),
            _ => (None, None),
        };
        SuppressedCommit {
            behavior,
            file,
            line,
            beyond: bnd.map(|b| b.display.clone()),
            reason: why(bit).unwrap_or_else(|| "a CommitBehavior on every route".to_string()),
        }
    });
    Some(CommitSplit {
        commit_ix,
        commit_extra,
        commit_twins,
        uncertain: Uncertain {
            ix: commit_uncertain,
            extra: extra_uncertain,
            twins: twins_uncertain,
        },
        error_uncertain,
        error_ix,
        error_extra,
        error_reason,
        suppressed,
    })
}

/// The callsiteId of a NON-terminal witness hop (the `callsiteId?` field TS reads on
/// the hop). EventDispatch has none. Terminal hops are handled separately.
fn hop_nonterminal_callsite_id(hop: &WitnessHop) -> Option<&str> {
    match hop {
        WitnessHop::Call { callsite_id, .. }
        | WitnessHop::VariableTypedCall { callsite_id, .. }
        | WitnessHop::InterfaceDispatch { callsite_id, .. } => Some(callsite_id),
        WitnessHop::ObjectRun { callsite_id, .. } => callsite_id.as_deref(),
        // ENG-691: a platform event runs under its raising call's context.
        WitnessHop::PlatformEvent { callsite_id, .. } => Some(callsite_id),
        WitnessHop::EventDispatch { .. }
        | WitnessHop::ImplicitTrigger { .. }
        | WitnessHop::TestHandler { .. } => None,
        WitnessHop::Terminal { .. } => None,
    }
}

/// `computePathConditionality` (digest-query.ts) — conditionality of ONE raw witness
/// path, derived from each hop's OWN context. The terminal context comes from THIS
/// path's terminal hop (its operationId, else callsiteId), NOT the effect-level
/// shortest-path terminal. This is the #8 fix: per-path terminal threading.
fn compute_path_conditionality(
    path: &WitnessPath,
    cs_ctx: &HashMap<&str, Option<&str>>,
    op_ctx: &HashMap<&str, Option<&str>>,
) -> crate::engine::l5::conditionality::EffectConditionality {
    use crate::engine::l5::conditionality::{
        CONDITIONAL, UNCONDITIONAL, UNKNOWN, context_to_conditionality, path_conditionality, rank,
    };
    // One non-terminal hop's own conditionality: the most restrictive of its
    // contexts, `unknown` contaminating.
    let hop_conditionality = |hop: &WitnessHop| match hop {
        // #96 D5: the firing operation's own control context, plus the
        // conditional floor when the trigger may not fire (`Maybe`).
        WitnessHop::ImplicitTrigger {
            operation_id,
            fires,
            ..
        } => {
            let op =
                context_to_conditionality(op_ctx.get(operation_id.as_str()).copied().flatten());
            if *fires == TriggerFires::Maybe {
                path_conditionality(&[op, CONDITIONAL], UNCONDITIONAL)
            } else {
                op
            }
        }
        // B6 round 2: a run into a trigger the run may finish without running
        // (a report's `OnAfterGetRecord` with no record): the call site's own
        // context, plus the conditional floor.
        WitnessHop::ObjectRun {
            callsite_id,
            fires: Some(TriggerFires::Maybe),
            ..
        } => {
            let site = match callsite_id {
                Some(csid) => {
                    context_to_conditionality(cs_ctx.get(csid.as_str()).copied().flatten())
                }
                None => UNKNOWN,
            };
            path_conditionality(&[site, CONDITIONAL], UNCONDITIONAL)
        }
        WitnessHop::VariableTypedCall {
            callsite_id,
            fires: Some(TriggerFires::Maybe),
            ..
        } => {
            let site =
                context_to_conditionality(cs_ctx.get(callsite_id.as_str()).copied().flatten());
            path_conditionality(&[site, CONDITIONAL], UNCONDITIONAL)
        }
        // ENG-691 (review r2): a platform event the call only MAY raise (an unseen filter
        // text, a date word, a reading one of two): the call's context plus the conditional
        // floor. The site falls back to an operation's context (a record-operation raise).
        WitnessHop::PlatformEvent {
            callsite_id, fires, ..
        } => {
            let site = cs_ctx
                .get(callsite_id.as_str())
                .or_else(|| op_ctx.get(callsite_id.as_str()))
                .map_or(UNKNOWN, |c| context_to_conditionality(*c));
            if *fires == TriggerFires::Maybe {
                path_conditionality(&[site, CONDITIONAL], UNCONDITIONAL)
            } else {
                site
            }
        }
        _ => match hop_nonterminal_callsite_id(hop) {
            Some(csid) => context_to_conditionality(cs_ctx.get(csid).copied().flatten()),
            None => UNKNOWN,
        },
    };
    let mut hop_contexts: Vec<crate::engine::l5::conditionality::EffectConditionality> = Vec::new();
    let mut terminal_ctx = UNKNOWN;
    for (i, hop) in path.hops.iter().map(|h| &**h).enumerate() {
        if let WitnessHop::Terminal {
            operation_id,
            callsite_id,
            ..
        } = hop
        {
            terminal_ctx = if let Some(op) = operation_id {
                context_to_conditionality(op_ctx.get(op.as_str()).copied().flatten())
            } else if let Some(cs) = callsite_id {
                context_to_conditionality(cs_ctx.get(cs.as_str()).copied().flatten())
            } else {
                UNKNOWN
            };
            continue;
        }
        // A step's equal-JSON parallel edges: the least restrictive counts,
        // as when each was its own path (the choices per step are
        // independent, so the least restrictive path takes the least
        // restrictive edge of every step).
        let step = path
            .alternatives
            .iter()
            .filter(|(at, _)| *at == i)
            .map(|(_, alt)| hop_conditionality(alt))
            .fold(hop_conditionality(hop), |best, c| {
                match (rank(best), rank(c)) {
                    (Some(b), Some(r)) if r >= b => best,
                    (Some(_), None) => best,
                    _ => c,
                }
            });
        hop_contexts.push(step);
    }
    path_conditionality(&hop_contexts, terminal_ctx)
}

/// `digestQuery` (digest-query.ts) — per-root effect build. Roots in input order;
/// entries sorted by routineId at the end. `return_summaries` + `isolated_event_ids`
/// drive the S4 ordering engine (compute_ordering) — None for the S3-only path.
///
/// `ordering_witness_only`: when `true` (the ordering-only path), skip
/// `reconstruct_witness_paths` for effect types that the ordering engine never
/// grades.  The ordering engine only looks at: DB_INSERT, DB_MODIFY, DB_DELETE,
/// COMMIT, HTTP, FILE, UI_CONFIRM, UI_MESSAGE, UI_WINDOW_OPEN, ERROR_THROW.
/// Effects outside that set are still emitted (digest shape unchanged) but with
/// empty `via_paths` — the ordering engine ignores them at line ~294 of
/// ordering_engine.rs (`if via_paths.is_empty() { if owner != routine_id { return
/// None; } return Some(... chain: empty ...); }`).  This eliminates ~80% of the
/// witness-reconstruction work from `compute_digest_effects_for_ordering_with`.
fn digest_query(
    snap: &CapabilitySnapshot,
    roots: &[String],
    return_summaries: Option<&HashMap<String, crate::engine::return_summary::RoutineReturnSummary>>,
    isolated_event_ids: Option<&std::collections::HashSet<String>>,
    ordering_witness_only: bool,
) -> Vec<DigestEntryResult> {
    digest_query_reads(
        snap,
        roots,
        return_summaries,
        isolated_event_ids,
        ordering_witness_only,
        false,
        BoundaryMode::On,
    )
}

/// [`digest_query`] with `include_reads` (digest's `--include-reads`, #246):
/// table reads become `DB_READ` effects (see [`digest_one_root`]), under
/// `boundary`.
fn digest_query_reads(
    snap: &CapabilitySnapshot,
    roots: &[String],
    return_summaries: Option<&HashMap<String, crate::engine::return_summary::RoutineReturnSummary>>,
    isolated_event_ids: Option<&std::collections::HashSet<String>>,
    ordering_witness_only: bool,
    include_reads: bool,
    boundary: BoundaryMode,
) -> Vec<DigestEntryResult> {
    let mut entries = digest_query_with(
        snap,
        roots,
        return_summaries,
        isolated_event_ids,
        ordering_witness_only,
        include_reads,
        boundary,
        |e| e,
    );
    // Sort entries by routineId.
    entries.sort_by(|a, b| a.routine_id.cmp(&b.routine_id));
    entries
}

/// [`digest_query`] with each root's entry passed through `reduce` on the worker
/// that built it — a caller that keeps only a summary of each entry never holds
/// every entry at once. Results are in `roots` order (unsorted).
#[allow(clippy::too_many_arguments)]
fn digest_query_with<T: Send>(
    snap: &CapabilitySnapshot,
    roots: &[String],
    return_summaries: Option<&HashMap<String, crate::engine::return_summary::RoutineReturnSummary>>,
    isolated_event_ids: Option<&std::collections::HashSet<String>>,
    ordering_witness_only: bool,
    include_reads: bool,
    boundary: BoundaryMode,
    reduce: impl Fn(DigestEntryResult) -> T + Sync,
) -> Vec<T> {
    with_query_cx(snap, boundary, |cx| {
        cx.run(
            roots,
            return_summaries,
            isolated_event_ids,
            ordering_witness_only,
            include_reads,
            reduce,
        )
    })
}

/// The per-tree half of a digest query: the tree's indexes and lookups, and
/// the carrier cache every root's witnesses share. Built once by
/// [`with_query_cx`]; [`QueryCx::run`] then answers any batch of roots off
/// it, so a reader that streams its roots in batches
/// ([`crate::engine::l5::digest_cli::digest_effects_chunks`]) builds them
/// once, not once per batch.
pub(crate) struct QueryCx<'a, 'i> {
    snap: &'a CapabilitySnapshot,
    idx: &'i FingerprintIndexes<'a>,
    callsite_by_id_str: &'a HashMap<&'a str, &'a SnapshotCallsiteEvidence>,
    cs_ctx: &'a HashMap<&'a str, Option<&'a str>>,
    op_ctx: &'a HashMap<&'a str, Option<&'a str>>,
    ordering_index: &'a crate::engine::l5::ordering_engine::OrderingIndex<'a>,
    carrier_cache: &'i CarrierCache<'i>,
    /// B4/L16: the tree's `[CommitBehavior]` graph; `None` when no routine
    /// declares one.
    commit_scopes: Option<&'i CbGraph<'i>>,
}

/// Build [`QueryCx`] over `snap` under `boundary` and hand it to `f`.
pub(crate) fn with_query_cx<R>(
    snap: &CapabilitySnapshot,
    boundary: BoundaryMode,
    f: impl FnOnce(&QueryCx<'_, '_>) -> R,
) -> R {
    let idx = {
        let _s = crate::engine::perf_trace::span("digest", "digest.fingerprint_indexes");
        build_fingerprint_indexes_in(snap, boundary)
    };

    // callsiteById (&str-keyed) for the ordering engine's cross-hop substrate.
    let mut callsite_by_id_str: HashMap<&str, &SnapshotCallsiteEvidence> = HashMap::new();
    for cs in &snap.callsite_index {
        callsite_by_id_str.insert(cs.callsite_id.as_str(), cs);
    }

    // controlContext lookups for per-path conditionality (#8). Built once.
    let cs_ctx: HashMap<&str, Option<&str>> = snap
        .callsite_index
        .iter()
        .map(|cs| (cs.callsite_id.as_str(), cs.control_context.as_deref()))
        .collect();
    let op_ctx: HashMap<&str, Option<&str>> = snap
        .operation_index
        .iter()
        .map(|op| (op.operation_id.as_str(), op.control_context.as_deref()))
        .collect();
    let ordering_index = crate::engine::l5::ordering_engine::OrderingIndex::new(snap);
    let carrier_cache = CarrierCache::default();
    // B4/L16: the tree's `[CommitBehavior]` graph (`None`: none declared).
    let commit_scopes = CbGraph::of_tree(snap);
    f(&QueryCx {
        snap,
        idx: &idx,
        callsite_by_id_str: &callsite_by_id_str,
        cs_ctx: &cs_ctx,
        op_ctx: &op_ctx,
        ordering_index: &ordering_index,
        carrier_cache: &carrier_cache,
        commit_scopes: commit_scopes.as_ref(),
    })
}

impl QueryCx<'_, '_> {
    /// Each root's entry passed through `reduce`, in `roots` order
    /// (unsorted); a root that yields no entry is left out.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run<T: Send>(
        &self,
        roots: &[String],
        return_summaries: Option<
            &HashMap<String, crate::engine::return_summary::RoutineReturnSummary>,
        >,
        isolated_event_ids: Option<&std::collections::HashSet<String>>,
        ordering_witness_only: bool,
        include_reads: bool,
        reduce: impl Fn(DigestEntryResult) -> T + Sync,
    ) -> Vec<T> {
        // Per-root computation is embarrassingly parallel: every input below is an
        // immutable `&` reference (snap/idx/maps), each root's witness reconstruction +
        // ordering pass is independent and internally deterministic, and `roots` is
        // deduped so `routine_id` keys are unique — the indexed `par_iter` collects in
        // `roots` order regardless of scheduling order. Runs on
        // the GLOBAL rayon pool (no AL-source lowering happens here — the big-stack pool
        // is only for the CST lowerer; witness BFS is heap-based with MAX_DEPTH = 64).
        use rayon::prelude::*;
        let _roots_span = crate::engine::perf_trace::span("digest", "digest.roots");
        roots
            .par_iter()
            .filter_map(|rid| {
                digest_one_root(
                    rid,
                    self.snap,
                    self.idx,
                    self.callsite_by_id_str,
                    self.cs_ctx,
                    self.op_ctx,
                    self.ordering_index,
                    self.carrier_cache,
                    return_summaries,
                    isolated_event_ids,
                    ordering_witness_only,
                    include_reads,
                    self.commit_scopes,
                )
                .map(&reduce)
            })
            .collect()
    }
}

/// tempState of a fact's originating table-write (the physical-write filter's
/// input) — a plain field projection off `fact.extra`, NOT part of the expensive
/// witness-BFS half of `digest_one_root`'s loop, so it stays cheap to recompute for
/// an identity-duplicate fact whose BFS reconstruction is skipped.
fn fact_temp_state_of(fact: &Fact) -> Option<SnapTempState> {
    match fact.extra() {
        Some(SnapCapabilityExtra::Table { temp_state, .. }) => temp_state.clone(),
        _ => None,
    }
}

/// The snapshot-layer twin of `l4::cone_derived::fact_is_known_temp`, over a
/// `SnapTempState` rather than an L4 `PTempState`: true only for the exact
/// `known/true` signal. Absent, `Unknown` and parameter-dependent temp state all
/// read as NOT known-temp, exactly as the L4 predicate treats them — so the
/// class is TOTAL, never undefined.
pub(crate) fn is_known_temp_state(ts: Option<&SnapTempState>) -> bool {
    crate::program::body::features::known_temp_suppresses(ts.and_then(SnapTempState::known_value))
}

/// `is_known_temp_state` over a whole snapshot fact.
///
/// ⟨issue 32 / issue 33⟩ The witness terminal matcher `fact_equivalent` does not
/// compare temp state at all, while the ordering engine grades an occurrence
/// physical-or-not from the FACT's temp state. Those are two different objects,
/// so a physical fact can terminate on a temp operation and produce an
/// occurrence that is graded physical while anchored at an in-memory write.
///
/// **This was already reachable before issue 33 — the guard fixes a LIVE bug and
/// issue 33 only widens its reach.** It is tempting to say the cone's key
/// collapse masked it (a physical representative that shares a temp one's key
/// was discarded, so the pairing never arose), but `fact_equivalent` is strictly
/// WEAKER than `inherited_fact_key`: it ignores `confidence` entirely and treats
/// `resource_id: None` as a WILDCARD, comparing rids only when both are `Some`.
/// So a direct fact can be a terminal candidate for a fact it never shared a
/// cone key with. That wildcard is sufficient on its own — no ordering argument
/// is needed, and an earlier draft of this comment gave one that was FALSE (it
/// claimed a `None`-rid fact sorts FIRST; `capability_fact_sort_key` joins the
/// parts with `|` = 0x7C, which is above every byte a real rid starts with, so
/// an empty rid field sorts LAST). Shape on master, with no mixed cone key
/// anywhere:
///
/// ```text
/// Y:  TempRec.Insert()   // table unresolvable -> rid None, confidence
///                        //   "unresolved", temp_state known/true
///     Z()
/// Z:  Rec.Insert()       // table T, confidence "static", known/false
/// R:  Y()
/// ```
///
/// `R` inherits the physical `insert` of `T`; the BFS reaches `Y` first; `Y`'s
/// ONLY direct fact is the `None`-rid known-temp one, so there is nothing for
/// the scan to prefer; `fact_equivalent` returns true because the rid is
/// unconstrained, and the occurrence is graded physical from the FACT while
/// anchored at the in-memory op. Consequence for review and triage: the
/// guard is NOT inert on existing output — it can move `evidence` /
/// `evidence_operation_id` → `dedupe_key` → `canonical_key` → `occurrence_id`
/// for facts that exist today, and the paired seed guard shrinks `valid_nodes`,
/// which can drop `via_paths` and so change `build_canonical_key`'s link
/// signature. A "no golden moved" result cannot rule that out, because the
/// golden corpus contains zero mixed keys by measurement.
fn is_known_temp_snap(fact: &Fact) -> bool {
    is_known_temp_state(fact_temp_state_of(fact).as_ref())
}

/// The MERGE branch's tempState combination rule, extracted so the identity-duplicate
/// normalization path (see `digest_one_root`) can re-apply it exactly. Conservative:
/// stays known-temp only if BOTH sides are known-temp; otherwise degrades to the new
/// side once the existing side is no longer trusted-known. NOT assumed idempotent —
/// an intervening, different-identity fact sharing the same `dedupe_key` may have
/// changed the accumulator's `temp_state` since this identity's own first
/// contribution, so callers must always pass the CURRENT stored value, never skip
/// the recomputation.
fn merge_temp_state(
    existing: &Option<SnapTempState>,
    new: &Option<SnapTempState>,
) -> Option<SnapTempState> {
    let is_known_temp = |t: &Option<SnapTempState>| is_known_temp_state(t.as_ref());
    // ENG-1026: one stored record is enough for a table write, whichever fact came first.
    let stored = matches!(new, Some(SnapTempState::Known { value: false }));
    if is_known_temp(existing) && is_known_temp(new) {
        existing.clone()
    } else if is_known_temp(existing) || stored {
        new.clone()
    } else {
        existing.clone()
    }
}

/// The streaming top-k merge of an effect's via paths (spec §14.3.1a). Every
/// output of the all-paths merge ([`merge_normalize_via_paths`], kept as the
/// test oracle) is a fold, so an effect keeps only:
/// - the `MAX_VIA_PATHS + 1` smallest distinct paths in `key_cmp` order. A path
///   larger than every kept one is dropped, and a dropped path can never
///   return: the window only ever takes smaller ones;
/// - the least restrictive ranked conditionality offered. Equal paths kept the
///   least restrictive of their run, and `effect_conditionality` takes the
///   least over the runs, so it is the least over every path; the effect has
///   an unconditional path exactly when that least one is unconditional;
/// - whether an input witness was truncated or hit a limit.
#[derive(Default)]
struct ViaWindow {
    paths: Vec<ProjPath>,
    least: Option<crate::engine::l5::conditionality::EffectConditionality>,
    truncated: bool,
}

impl ViaWindow {
    fn offer(
        &mut self,
        path: ProjPath,
        cond: crate::engine::l5::conditionality::EffectConditionality,
    ) {
        self.fold_cond(cond);
        if let Err(at) = self.paths.binary_search_by(|p| p.key_cmp(&path))
            && at <= MAX_VIA_PATHS
        {
            self.paths.insert(at, path);
            self.paths.truncate(MAX_VIA_PATHS + 1);
        }
    }

    /// A path's conditionality, without the path (a twin's, whose projection
    /// is already offered).
    fn fold_cond(&mut self, cond: crate::engine::l5::conditionality::EffectConditionality) {
        use crate::engine::l5::conditionality::rank;
        if let Some(r) = rank(cond)
            && self.least.and_then(rank).is_none_or(|l| r < l)
        {
            self.least = Some(cond);
        }
    }

    /// The printed via paths.
    fn printed(&self) -> Vec<Vec<QueryWitnessHop>> {
        self.paths
            .iter()
            .take(MAX_VIA_PATHS)
            .map(ProjPath::materialize)
            .collect()
    }

    /// `viaPathsTruncated`: an input was truncated, or more than
    /// `MAX_VIA_PATHS` distinct paths exist.
    fn truncated(&self) -> bool {
        self.truncated || self.paths.len() > MAX_VIA_PATHS
    }

    /// `effect_conditionality` over every path offered.
    fn conditionality(&self) -> crate::engine::l5::conditionality::EffectConditionality {
        crate::engine::l5::conditionality::effect_conditionality(
            &[self
                .least
                .unwrap_or(crate::engine::l5::conditionality::UNKNOWN)],
            self.truncated(),
        )
    }
}

// W10's counters (test builds): effects whose window was checked against the
// all-paths merge, and those of them that merged several inputs or
// overflowed the window.
#[cfg(test)]
pub(crate) static W10_CHECKED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
pub(crate) static W10_MERGED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// W10's oracle beside each effect's [`ViaWindow`] (test builds only): the
/// all-paths merge, fed exactly what the old digest fed it.
#[cfg(test)]
#[derive(Default)]
struct MergeShadow {
    paths: Vec<ProjPath>,
    conds: Vec<crate::engine::l5::conditionality::EffectConditionality>,
    truncated: bool,
    via: Vec<Vec<QueryWitnessHop>>,
    inputs: usize,
}

#[cfg(test)]
impl MergeShadow {
    fn merge(
        &mut self,
        paths: &[ProjPath],
        conds: &[crate::engine::l5::conditionality::EffectConditionality],
        truncated: bool,
    ) {
        let (via, t, all, all_conds) = merge_normalize_via_paths(
            &self.paths,
            &self.conds,
            self.truncated,
            paths,
            conds,
            truncated,
            MAX_VIA_PATHS,
        );
        *self = MergeShadow {
            paths: all,
            conds: all_conds,
            truncated: t,
            via,
            inputs: self.inputs + 1,
        };
    }

    fn check(&self, window: &ViaWindow) {
        use std::sync::atomic::Ordering;
        let json =
            |v: &[Vec<QueryWitnessHop>]| v.iter().map(|h| query_hops_json(h)).collect::<Vec<_>>();
        assert_eq!(
            json(&window.printed()),
            json(&self.via),
            "W10: printed paths"
        );
        assert_eq!(window.truncated(), self.truncated, "W10: viaPathsTruncated");
        assert_eq!(
            window.conditionality(),
            crate::engine::l5::conditionality::effect_conditionality(&self.conds, self.truncated),
            "W10: conditionality"
        );
        W10_CHECKED.fetch_add(1, Ordering::Relaxed);
        if self.inputs > 1 || self.paths.len() > MAX_VIA_PATHS {
            W10_MERGED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// [`merge_normalize_via_paths`]' output: the printed paths, the truncation,
/// and every distinct path with its conditionality.
#[cfg(test)]
type MergeOut = (
    Vec<Vec<QueryWitnessHop>>,
    bool,
    Vec<ProjPath>,
    Vec<crate::engine::l5::conditionality::EffectConditionality>,
);

/// The all-paths via-paths merge digest ran before the streaming
/// [`ViaWindow`]; kept as W10's oracle. Combines `existing_*` with `new_*` into
/// (path, conditionality, json) triples, stable-sorts by `(projected_len, json)`,
/// dedupes by json (first occurrence's path, the least restrictive conditionality
/// of the run, #69 D3), then caps `via_paths` at `max_paths` and ORs in
/// `had_truncation`.
///
/// Dedupe is adjacent-run: equal JSON implies equal length, so after the stable
/// sort every set of equal paths is one contiguous run with its first occurrence
/// first — the same survivor a first-wins `HashSet` over the JSON keeps.
#[cfg(test)]
fn merge_normalize_via_paths(
    existing_paths: &[ProjPath],
    existing_conds: &[crate::engine::l5::conditionality::EffectConditionality],
    existing_had_truncation: bool,
    new_paths: &[ProjPath],
    new_conds: &[crate::engine::l5::conditionality::EffectConditionality],
    new_truncated: bool,
    max_paths: usize,
) -> MergeOut {
    let mut merged: Vec<(
        ProjPath,
        crate::engine::l5::conditionality::EffectConditionality,
    )> = Vec::with_capacity(existing_paths.len() + new_paths.len());
    for (i, p) in existing_paths.iter().enumerate() {
        let c = existing_conds
            .get(i)
            .copied()
            .unwrap_or(crate::engine::l5::conditionality::UNKNOWN);
        merged.push((p.clone(), c));
    }
    for (p, c) in new_paths.iter().cloned().zip(new_conds.iter().copied()) {
        merged.push((p, c));
    }
    merged.sort_by(|a, b| a.0.key_cmp(&b.0));
    let mut unique_paths: Vec<ProjPath> = Vec::with_capacity(merged.len());
    let mut unique_conds: Vec<crate::engine::l5::conditionality::EffectConditionality> =
        Vec::with_capacity(merged.len());
    for (p, c) in merged {
        if unique_paths
            .last()
            .is_some_and(|last| last.key_cmp(&p) == std::cmp::Ordering::Equal)
        {
            // Equal projected paths keep the LEAST restrictive conditionality
            // (#69 D3): projection drops the terminal, so an unconditional
            // terminal must never hide behind a conditional twin. `unknown`
            // (no rank) never replaces a ranked one.
            let last = unique_conds.last_mut().expect("parallel to unique_paths");
            if let Some(r) = crate::engine::l5::conditionality::rank(c)
                && crate::engine::l5::conditionality::rank(last).is_none_or(|l| r < l)
            {
                *last = c;
            }
            continue;
        }
        unique_paths.push(p);
        unique_conds.push(c);
    }
    let had_truncation = existing_had_truncation || new_truncated || unique_paths.len() > max_paths;
    let via: Vec<Vec<QueryWitnessHop>> = unique_paths
        .iter()
        .take(max_paths)
        .map(ProjPath::materialize)
        .collect();
    (via, had_truncation, unique_paths, unique_conds)
}

/// Per-identity dedup state (see `effect_fact_loop_identity`'s doc and
/// `digest_one_root`'s identity-duplicate handling).
enum IdentitySeen {
    /// First occurrence's contribution landed at these `effect_map` positions
    /// (via either a fresh insert or a live merge into a pre-existing entry
    /// from a DIFFERENT identity sharing the same key): one per part, the
    /// per-resource effect and each rule-B group (spec §14.3.5 item 3).
    First(Vec<usize>),
    /// A duplicate has already been merge-normalized into the entry above; the
    /// normalized list is a fixed point for any further identical duplicate (see
    /// the `IdentitySeen::First` match arm's comment in `digest_one_root`).
    Normalized,
}

/// Per-root body of `digest_query` — extracted so the root loop can be driven by
/// `rayon::par_iter`. Pure over its immutable inputs; returns `None` when the root
/// has no display entry (mirrors the original loop's early `continue`).
#[allow(clippy::too_many_arguments)]
fn digest_one_root<'i>(
    rid: &str,
    snap: &CapabilitySnapshot,
    idx: &'i FingerprintIndexes<'_>,
    callsite_by_id_str: &HashMap<&str, &SnapshotCallsiteEvidence>,
    cs_ctx: &HashMap<&str, Option<&str>>,
    op_ctx: &HashMap<&str, Option<&str>>,
    ordering_index: &crate::engine::l5::ordering_engine::OrderingIndex<'_>,
    carrier_cache: &CarrierCache<'i>,
    return_summaries: Option<&HashMap<String, crate::engine::return_summary::RoutineReturnSummary>>,
    isolated_event_ids: Option<&std::collections::HashSet<String>>,
    ordering_witness_only: bool,
    include_reads: bool,
    commit_scopes: Option<&CbGraph<'_>>,
) -> Option<DigestEntryResult> {
    {
        let display = idx.routine_display_by_id.get(rid).cloned()?;
        // B4/L16: the `[CommitBehavior]` graph, when a declaring routine is
        // on some route from this root.
        let cb = commit_scopes.filter(|cb| !cb.root_unaffected(rid));
        // What each routine this root reaches runs under, built on the first
        // crossing that needs it (one walk of the root's reach).
        let cb_root: std::cell::OnceCell<crate::engine::l5::commit_scope::RootStates> =
            std::cell::OnceCell::new();
        let mut suppressed_commits: BTreeSet<SuppressedCommit> = BTreeSet::new();

        let empty_facts: Vec<&Fact> = Vec::new();
        let all_facts = idx.facts_by_routine.get(rid).unwrap_or(&empty_facts);

        // `--include-reads` (#246): a table read is `DB_READ`. `map_op` itself
        // stays read-blind, so ordering, prove and r4f never see one.
        let effect_type_with_reads = |f: &Fact| {
            effect_type_of(f).or_else(|| {
                (include_reads && f.op() == "read" && f.resource_kind() == "table")
                    .then_some("DB_READ")
            })
        };

        // Effect-fact filter: drop op=="execute"&&dispatch; keep iff effectTypeOf!=None.
        let effect_facts: Vec<&Fact> = all_facts
            .iter()
            .copied()
            .filter(|f| {
                if f.op() == "execute"
                    && matches!(f.extra(), Some(SnapCapabilityExtra::Dispatch { .. }))
                {
                    return false;
                }
                effect_type_with_reads(f).is_some()
            })
            .collect();
        // ENG-1303: and for each HTTP method that the root only reaches where its value rules the call
        // out, one such call: the cone has no fact of it, and the reader names what is ruled out.
        let mut ruled_out: BTreeMap<&str, Fact> = BTreeMap::new();
        if !ordering_witness_only && !idx.pd.sends.is_empty() {
            let calls =
                (idx.direct_facts_by_op_kind).get(&("send".to_string(), "http".to_string()));
            for site in calls.into_iter().flatten() {
                if let Some(method) = http_method_of(site)
                    && idx.sends(rid, site) == Some(None)
                    // A direct fact is a call of the root's own; only an inherited one is searched.
                    && !(effect_facts.iter())
                        .any(|f| f.provenance() != "direct" && http_method_of(f) == Some(method))
                {
                    ruled_out.entry(method).or_insert_with(|| {
                        let mut fields = site.fields();
                        fields.subject = rid.to_string();
                        fields.provenance = "inherited".to_string();
                        fields.into()
                    });
                }
            }
        }

        // effectMap (IndexMap, insertion order) — ordered Vec of (key, AccumulatedEffect).
        struct AccumulatedEffect {
            effect_type: &'static str,
            detail: Vec<(String, String)>,
            provenance: &'static str,
            evidence: SourceAnchorContract,
            evidence_operation_id: Option<String>,
            evidence_callsite_id: Option<String>,
            /// Every path merged in, each with the conditionality of its own
            /// terminal hop (#8), as the streaming top-k merge keeps them.
            via: ViaWindow,
            /// S4-internal (NOT serialized in the digest-effects golden): the
            /// originating table-write fact's tempState (for the physical-write filter).
            temp_state: Option<SnapTempState>,
            /// The fact's subject (stable id) — used for the evidence-unavailable diagnostic.
            fact_subject: String,
            /// Every merged fact's originating `witness_operation_id` (#65).
            origin_operation_ids: BTreeSet<String>,
            /// Rule B (spec §14.3.5 item 3): a grouped boundary effect, its
            /// boundary and its resources (resource id → display or id).
            group: Option<(Rc<BoundaryEnd>, BTreeMap<String, String>)>,
            /// G33: a group's facts' originating operations per resource;
            /// `None` once one of its facts names no operation.
            group_ops: BTreeMap<String, Option<BTreeSet<String>>>,
            /// ENG-1026: the distinct temp states of a group's writes, per resource.
            group_states: BTreeMap<String, Vec<Option<SnapTempState>>>,
            /// A group's facts that name no resource (an unresolved table
            /// write in the dependency): the group's resource list is then
            /// not the whole of what it writes.
            group_unresolved: usize,
            /// ENG-1303: every way merged in is ruled out: a row of [`DigestEntryResult::ruled_out`].
            ruled_out: bool,
        }
        let mut effect_map: Vec<(String, AccumulatedEffect)> = Vec::new();
        // O(1) key → position index over effect_map (same keys, same positions —
        // the Vec keeps insertion order for output; this only replaces the O(F)
        // `iter().position()` scan that made the loop O(F²) on 1500-fact roots).
        let mut effect_index: HashMap<String, usize> = HashMap::new();
        // Merge-identity dedup (see `effect_fact_loop_identity`'s doc): facts whose
        // ENTIRE consumed field set is equal produce a byte-identical loop
        // contribution, so the expensive witness is skipped for every occurrence
        // after the first. The FIRST duplicate additionally re-merges the target
        // accumulator's temp state (see the `IdentitySeen::First` match arm below)
        // — see review finding in
        // .superpowers/sdd/alsem-parallel/wit-task-2-fix-report.md.
        let mut identity_seen: HashMap<String, IdentitySeen> = HashMap::new();
        // This root's built witness hops and first-hop DAGs, shared by every
        // witness of the root (spec §14.3.1 item 3).
        let mut hop_cache = HopCache::default();
        let mut dag_cache = DagCache::default();
        // The site search's DAG per carrier key (`reconstruct_site_witnesses`),
        // and the effect types whose site list it could not finish.
        let mut site_dags: HashMap<CarrierKey, Rc<WitDag<'_>>> = HashMap::new();
        let mut partial_site_types: BTreeSet<&'static str> = BTreeSet::new();
        // W10's oracle per effect, parallel to `effect_map` (test builds only).
        #[cfg(test)]
        let mut shadows: Vec<MergeShadow> = Vec::new();

        // Effect types the ordering engine grades (FIX 2). When `ordering_witness_only`
        // is set we skip witness reconstruction for effect types outside this set —
        // the ordering engine drops effects with empty via_paths whose owner != root
        // and treats same-root effects as direct (empty CallChain). This eliminates
        // ~80% of witness-reconstruction calls from the ordering-only digest path.
        const ORDERING_RELEVANT: &[&str] = &[
            "DB_INSERT",
            "DB_MODIFY",
            "DB_DELETE",
            "COMMIT",
            "HTTP",
            "FILE",
            "UI_CONFIRM",
            "UI_MESSAGE",
            "UI_WINDOW_OPEN",
            "ERROR_THROW",
        ];

        let kept = effect_facts.iter().map(|&f| (f, false));
        for (fact, none_sends) in kept.chain(ruled_out.values().map(|f| (f, true))) {
            let Some(effect_type) = effect_type_with_reads(fact) else {
                continue;
            };
            let detail = effect_detail_of(fact, &idx.stable_id_to_display);
            let identity = effect_fact_loop_identity(fact, &detail);

            // Merge-identity dedup — see effect_fact_loop_identity's doc AND
            // IdentitySeen's doc. Must run BEFORE reconstruct_witness_paths (the
            // expensive half); keeps insertion order unchanged (the target
            // accumulator entry's POSITION never moves, only its stored fields).
            match identity_seen.get(&identity) {
                Some(IdentitySeen::Normalized) => {
                    // SECOND+ duplicate: `merge_temp_state` re-applied with the
                    // SAME tempState input twice in a row is a no-op (see that
                    // function's doc) — so there is nothing left to do here.
                    continue;
                }
                Some(IdentitySeen::First(positions)) => {
                    // FIRST duplicate of this identity, WITHOUT re-running the
                    // witness. Its own paths are a proven subset of the entries'
                    // (identical inputs ⇒ identical outcome — see
                    // `effect_fact_loop_identity`'s doc), and offering a window
                    // paths it already holds changes nothing (nor adding a group a
                    // resource it already lists), so only the temp state is
                    // merged, into every entry the identity reached.
                    let dup_temp_state = fact_temp_state_of(fact);
                    for &pos in positions {
                        #[cfg(test)]
                        {
                            shadows[pos].merge(&[], &[], false);
                        }
                        let acc = &mut effect_map[pos].1;
                        // temp_state is NOT assumed idempotent (unlike the paths
                        // above): a different identity sharing this entry's key may
                        // have mutated it since this identity's first occurrence, so
                        // it is cheaply recomputed for real with the SAME merge
                        // formula and this duplicate's own tempState.
                        acc.temp_state = merge_temp_state(&acc.temp_state, &dup_temp_state);
                    }

                    identity_seen.insert(identity, IdentitySeen::Normalized);
                    continue;
                }
                None => {}
            }

            // A SITE_ENUMERATED inherited fact gives one outcome per site and
            // per crossing; every other fact one (as does a site search that
            // found none: the representative's witness says why).
            // FIX 2: neither search for a type the ordering engine never grades, when only
            // that engine reads the entry.
            let graded = !ordering_witness_only || ORDERING_RELEVANT.contains(&effect_type);
            let mut site_outcomes = Vec::new();
            if graded && fact.provenance() != "direct" && SITE_ENUMERATED.contains(&effect_type) {
                let sites = reconstruct_site_witnesses(
                    rid,
                    fact,
                    idx,
                    HARD_PATH_CAP,
                    &mut hop_cache,
                    carrier_cache,
                    &mut site_dags,
                );
                if sites.partial && !none_sends {
                    partial_site_types.insert(effect_type);
                }
                site_outcomes = sites.outcomes;
                site_outcomes.retain(|o| !o.2 || !ordering_witness_only);
            }
            let mut outcomes: Vec<(WitnessOutcomeExt, Option<&Fact>, bool)> = site_outcomes;
            if none_sends {
                outcomes.iter_mut().for_each(|o| o.2 = true);
            } else if outcomes.iter().all(|o| o.2) {
                let own = if graded {
                    reconstruct_witness_paths(
                        rid,
                        fact,
                        idx,
                        HARD_PATH_CAP,
                        &mut hop_cache,
                        &mut dag_cache,
                        carrier_cache,
                    )
                } else {
                    WitnessOutcomeExt {
                        paths: Vec::new(),
                        truncated: false,
                        incomplete: false,
                        limit_hit: false,
                        diagnostics: Vec::new(),
                        projected: None,
                        twins: Vec::new(),
                        ends: Vec::new(),
                    }
                };
                outcomes.push((own, None, false));
            }

            let mut positions: Vec<usize> = Vec::new();
            for (mut outcome, site, ruled_out) in outcomes {
                // A site's row carries the site's own detail (`SiteWitnesses`).
                let detail = match site {
                    Some(s) => {
                        let mut detail = effect_detail_of(s, &idx.stable_id_to_display);
                        // ...but whether it surely sends is the root's to say (ENG-1303).
                        if idx.sends(rid, s) == Some(Some(false)) {
                            detail.retain(|(key, _)| key != "possible");
                        }
                        detail
                    }
                    None => detail.clone(),
                };
                // ...and its own operation: the representative's names ONE site,
                // so two sites of one carrier (two `Commit`s, or one per `#if`
                // arm) would both carry it, each row with its own line but the
                // same `operationId` (wave 2 final review, B2 item 2).
                let origin_op = site.unwrap_or(fact).witness_operation_id();
                // Project all paths to QueryWitnessHop[][] AND compute each raw path's
                // conditionality from its OWN terminal hop (#8 — must be done before
                // projection, which strips terminals).
                let projected_paths: Vec<ProjPath> = match outcome.projected.take() {
                    Some(pre) => pre,
                    None => outcome
                        .paths
                        .iter()
                        .map(|p| ProjPath::from_hops(project_path(p, rid, &display, idx)))
                        .collect(),
                };
                // The twins' conditionality counts too (their projection is a kept
                // path's).
                let twin_conds: Vec<crate::engine::l5::conditionality::EffectConditionality> =
                    outcome
                        .twins
                        .iter()
                        .map(|p| compute_path_conditionality(p, cs_ctx, op_ctx))
                        .collect();
                let input_truncated = outcome.truncated || outcome.limit_hit;
                // tempState of the originating table-write fact (physical-write filter).
                let fact_temp_state: Option<SnapTempState> = fact_temp_state_of(fact);

                // Rule B (spec §14.3.5 item 3): the fact's candidates partitioned by
                // end key, AFTER the enumeration. The paths with no boundary are the
                // fact's per-resource effect (a fact with no path keeps that one,
                // empty); each boundary identity is its own group with only its own
                // paths. Off rule B every path is in the first part.
                let end_of = |i: usize| outcome.ends.get(i).cloned().flatten();
                let plain: Vec<usize> = (0..outcome.paths.len())
                    .filter(|&i| end_of(i).is_none())
                    .collect();
                let mut parts: Vec<(Option<Rc<BoundaryEnd>>, Vec<usize>)> = Vec::new();
                if !plain.is_empty() || outcome.paths.is_empty() {
                    parts.push((None, plain));
                }
                for i in 0..outcome.paths.len() {
                    if let Some(b) = end_of(i) {
                        match parts
                            .iter_mut()
                            .find(|(k, _)| k.as_ref().is_some_and(|k| k.id == b.id))
                        {
                            Some(part) => part.1.push(i),
                            None => parts.push((Some(b), vec![i])),
                        }
                    }
                }

                // B4/L16: a COMMIT part splits by the `[CommitBehavior]` on its
                // routes into the paths that still commit and those that raise
                // an error (an `ERROR_IMPLICIT` row of its own); a commit no
                // route runs is listed as suppressed instead of as a row.
                // ENG-09: a checked run's own commit is no `Commit()`: no
                // `[CommitBehavior]` changes it, and it happens only when the
                // run ends without an error, which the caller survives (the
                // run returns `false`), so it is never `unconditional`.
                // ENG-22: the error a checked run raises itself needs a write
                // pending at the run, so it is never `unconditional` either;
                // both keep ids and groups of their own (`run_commit` names
                // either kind).
                // ENG-10: so does a try call's refusal error (raised only
                // where the server refuses the write inside it).
                let try_refusal = fact.resource_id()
                    == Some(crate::engine::l4::capability_cone::WRITE_IN_TRY)
                    && effect_type == "ERROR_IMPLICIT";
                let run_commit = (fact.resource_id()
                    == Some(crate::engine::l4::capability_cone::RUN_COMMIT)
                    && matches!(effect_type, "COMMIT" | "ERROR_IMPLICIT"))
                    || try_refusal;
                // ENG-482: a `Truncate`'s error marker is no resource either:
                // its group is its own, keyed and labelled by the marker.
                let truncate_error = fact.resource_id().filter(|r| {
                    effect_type == "ERROR_IMPLICIT"
                        && crate::engine::l4::capability_cone::is_error_marker(r)
                });
                let mut offers: Vec<PartOffer> = Vec::with_capacity(parts.len());
                for (bnd, ix) in parts {
                    let split = match cb {
                        Some(cb) if effect_type == "COMMIT" && !run_commit => {
                            split_commit_part(cb, &cb_root, rid, &outcome, bnd.as_deref(), &ix, idx)
                        }
                        _ => None,
                    };
                    let Some(split) = split else {
                        let (twins, uncertain) = if run_commit {
                            (
                                Some((0..outcome.twins.len()).collect()),
                                Uncertain {
                                    ix: ix.clone(),
                                    extra: false,
                                    twins: (0..outcome.twins.len()).collect(),
                                },
                            )
                        } else {
                            (None, Uncertain::default())
                        };
                        offers.push(PartOffer {
                            effect_type,
                            bnd,
                            ix,
                            extra: None,
                            twins,
                            error_reason: None,
                            uncertain,
                        });
                        continue;
                    };
                    if let Some(s) = split.suppressed {
                        suppressed_commits.insert(s);
                    }
                    if !split.commit_ix.is_empty() || split.commit_extra.is_some() {
                        offers.push(PartOffer {
                            effect_type,
                            bnd: bnd.clone(),
                            ix: split.commit_ix,
                            extra: split.commit_extra,
                            twins: Some(split.commit_twins),
                            error_reason: None,
                            uncertain: split.uncertain,
                        });
                    }
                    if !split.error_ix.is_empty() || split.error_extra.is_some() {
                        offers.push(PartOffer {
                            effect_type: "ERROR_IMPLICIT",
                            bnd,
                            ix: split.error_ix,
                            extra: split.error_extra,
                            twins: Some(Vec::new()),
                            error_reason: Some(split.error_reason.unwrap_or_else(|| {
                                "CommitBehavior Error on a routine of its route".to_string()
                            })),
                            uncertain: split.error_uncertain,
                        });
                    }
                }

                for offer in offers {
                    let PartOffer {
                        effect_type,
                        bnd,
                        ix,
                        extra,
                        twins: twin_sel,
                        error_reason,
                        uncertain,
                    } = offer;
                    // A commit turned into an error names why (B4/L16).
                    let detail = match &error_reason {
                        Some(r) => {
                            let mut d = detail.clone();
                            d.push(("commitBehavior".to_string(), r.clone()));
                            d
                        }
                        None => detail.clone(),
                    };
                    let terminal = ix
                        .first()
                        .map(|&i| &outcome.paths[i])
                        .or(extra.as_ref())
                        .and_then(|p| find_terminal(&p.hops));
                    let evidence = evidence_from_terminal(terminal);
                    let evidence_operation_id = match terminal {
                        Some(WitnessHop::Terminal {
                            operation_id: Some(op),
                            ..
                        }) => Some(op.clone()),
                        _ => None,
                    };
                    let evidence_callsite_id = match terminal {
                        Some(WitnessHop::Terminal {
                            callsite_id: Some(cs),
                            ..
                        }) => Some(cs.clone()),
                        _ => None,
                    };
                    let mut paths: Vec<ProjPath> =
                        ix.iter().map(|&i| projected_paths[i].clone()).collect();
                    // A group's terminal context is `unknown` (the callee is not
                    // analysed, spec §14.3.5 item 4), so each of its paths is.
                    let mut conds: Vec<crate::engine::l5::conditionality::EffectConditionality> =
                        match &bnd {
                            Some(_) => vec![crate::engine::l5::conditionality::UNKNOWN; ix.len()],
                            None => ix
                                .iter()
                                .map(|&i| {
                                    at_least_conditional(
                                        compute_path_conditionality(
                                            &outcome.paths[i],
                                            cs_ctx,
                                            op_ctx,
                                        ),
                                        uncertain.ix.contains(&i),
                                    )
                                })
                                .collect(),
                        };
                    // B4/L16: a route the commit-behavior search found for a
                    // behavior no listed path shows.
                    if let Some(p) = &extra {
                        paths.push(ProjPath::from_hops(project_path(p, rid, &display, idx)));
                        conds.push(at_least_conditional(
                            compute_path_conditionality(p, cs_ctx, op_ctx),
                            uncertain.extra,
                        ));
                    }
                    let selected_twins: Vec<
                        crate::engine::l5::conditionality::EffectConditionality,
                    >;
                    let part_twins: &[crate::engine::l5::conditionality::EffectConditionality] =
                        match (&bnd, &twin_sel) {
                            (Some(_), _) => &[],
                            (None, None) => &twin_conds,
                            (None, Some(sel)) => {
                                selected_twins = sel
                                    .iter()
                                    .map(|&t| {
                                        at_least_conditional(
                                            twin_conds[t],
                                            uncertain.twins.contains(&t),
                                        )
                                    })
                                    .collect();
                                &selected_twins
                            }
                        };
                    let key = match &bnd {
                        // (effect type with its temp class, boundary identity);
                        // ENG-09: a checked run's commit is its own group;
                        // ENG-482: so is each `Truncate` error marker's.
                        Some(b) => format!(
                            "B|{effect_type}{}{}|{}|{}",
                            if try_refusal {
                                "|try"
                            } else if run_commit {
                                "|run"
                            } else if truncate_error.is_some() {
                                "|"
                            } else {
                                ""
                            },
                            truncate_error.unwrap_or(""),
                            if is_known_temp_snap(fact) { "kt" } else { "nt" },
                            b.id
                        ),
                        None => dedupe_key(effect_type, terminal, fact, &detail),
                    };
                    // A commit's error row never merges with the commit's own.
                    let key = if error_reason.is_some() {
                        format!("CBE|{key}")
                    } else {
                        key
                    };
                    // Merge into the effect (or, for a new effect, into an empty
                    // window): ONE path serves both branches (#69 D3), so the
                    // truncation fold cannot be dropped from only one of them.
                    let merge = |acc: &mut AccumulatedEffect| {
                        for (p, &c) in paths.iter().zip(&conds) {
                            acc.via.offer(p.clone(), c);
                        }
                        for &c in part_twins {
                            acc.via.fold_cond(c);
                        }
                        acc.via.truncated |= input_truncated;
                        acc.ruled_out &= ruled_out;
                        // MCP output plan 1d (P2): only a database write can miss
                        // its table; a COMMIT, UI, ERROR, HTTP, FILE or background
                        // fact never has a resource, so it is no "unresolved" one.
                        if acc.group.is_some()
                            && fact.resource_id().is_none()
                            && acc.effect_type.starts_with("DB_")
                        {
                            acc.group_unresolved += 1;
                        }
                        // ENG-09: `checked-run` marks the commit's kind; it
                        // is no resource the group touches (nor, ENG-482, is
                        // a `Truncate` error marker).
                        if let (Some((_, resources)), Some(r)) = (
                            &mut acc.group,
                            fact.resource_id()
                                .filter(|_| !run_commit && truncate_error.is_none()),
                        ) {
                            resources.entry(r.to_string()).or_insert_with(|| {
                                resource_display_of(fact, &idx.stable_id_to_display)
                                    .unwrap_or_else(|| r.to_string())
                            });
                            let ops = acc
                                .group_ops
                                .entry(r.to_string())
                                .or_insert_with(|| Some(BTreeSet::new()));
                            match (origin_op, ops.as_mut()) {
                                (Some(op), Some(set)) => {
                                    set.insert(op.to_string());
                                }
                                (None, _) => *ops = None,
                                _ => {}
                            }
                            if matches!(effect_type, "DB_INSERT" | "DB_MODIFY" | "DB_DELETE") {
                                let states = acc.group_states.entry(r.to_string()).or_default();
                                if !states.contains(&fact_temp_state) {
                                    states.push(fact_temp_state.clone());
                                }
                            }
                        }
                    };

                    let final_pos = if let Some(pos) = effect_index.get(&key).copied() {
                        let merged_temp =
                            merge_temp_state(&effect_map[pos].1.temp_state, &fact_temp_state);
                        let acc = &mut effect_map[pos].1;
                        merge(acc);
                        acc.temp_state = merged_temp;
                        if acc.group.is_none() {
                            acc.origin_operation_ids
                                .extend(origin_op.map(str::to_string));
                        }
                        pos
                    } else {
                        let pos = effect_map.len();
                        effect_index.insert(key.clone(), pos);
                        let mut acc = AccumulatedEffect {
                            effect_type,
                            detail: detail.clone(),
                            provenance: if fact.provenance() == "direct" {
                                "direct"
                            } else {
                                "transitive"
                            },
                            evidence,
                            evidence_operation_id,
                            evidence_callsite_id,
                            via: ViaWindow::default(),
                            temp_state: fact_temp_state.clone(),
                            fact_subject: fact.subject().to_string(),
                            // A group names its resources, not the dependency's
                            // operations: no `detail.tempState` join (#65).
                            origin_operation_ids: if bnd.is_some() {
                                BTreeSet::new()
                            } else {
                                origin_op.map(str::to_string).into_iter().collect()
                            },
                            group: bnd.clone().map(|b| (b, BTreeMap::new())),
                            group_ops: BTreeMap::new(),
                            group_states: BTreeMap::new(),
                            group_unresolved: 0,
                            ruled_out,
                        };
                        merge(&mut acc);
                        effect_map.push((key, acc));
                        pos
                    };
                    // W10's oracle, fed what the all-paths merge was fed: each path,
                    // twins included (test builds only).
                    #[cfg(test)]
                    {
                        if shadows.len() == final_pos {
                            shadows.push(MergeShadow::default());
                        }
                        let twin_paths: Vec<ProjPath> = if bnd.is_some() {
                            Vec::new()
                        } else {
                            outcome
                                .twins
                                .iter()
                                .enumerate()
                                .filter(|(t, _)| twin_sel.as_ref().is_none_or(|s| s.contains(t)))
                                .map(|(_, p)| {
                                    ProjPath::from_hops(project_path(p, rid, &display, idx))
                                })
                                .collect()
                        };
                        let all = [paths.clone(), twin_paths].concat();
                        let all_conds = [conds.clone(), part_twins.to_vec()].concat();
                        shadows[final_pos].merge(&all, &all_conds, input_truncated);
                    }
                    if !positions.contains(&final_pos) {
                        positions.push(final_pos);
                    }
                }
            }

            // Record where this identity's own (first) contribution landed, so a
            // later duplicate can normalize the SAME entries without re-running
            // the witness — see `IdentitySeen`'s doc and the match above.
            identity_seen.insert(identity, IdentitySeen::First(positions));
        }

        // Materialize effects from effectMap.values() insertion order.
        #[cfg(test)]
        let mut shadows = shadows.into_iter();
        let mut effects: Vec<DigestEffectResult> = Vec::new();
        let mut ruled_out: Vec<DigestEffectResult> = Vec::new();
        for (_key, acc) in effect_map {
            #[cfg(test)]
            {
                shadows
                    .next()
                    .expect("one shadow per effect")
                    .check(&acc.via);
            }
            let via_paths = acc.via.printed();
            // Occurrence-build (canonical key + factId). A group's terminal is
            // its boundary, so two groups of one fact never share an id.
            // #369: a row with no terminal (no path kept) has no anchor id, so
            // every such row of one type and class shared one key; it is keyed
            // by its own first originating operation instead (below, with its
            // table).
            let no_terminal = acc.group.is_none()
                && acc.evidence_operation_id.is_none()
                && acc.evidence_callsite_id.is_none();
            let (terminal_evidence_kind, terminal_evidence_id) = match &acc.group {
                Some((b, _)) => ("boundary", b.id.clone()),
                None if acc.evidence_operation_id.is_some() => (
                    "operation",
                    acc.evidence_operation_id.clone().unwrap_or_default(),
                ),
                None if no_terminal && !acc.origin_operation_ids.is_empty() => (
                    "operation",
                    acc.origin_operation_ids
                        .first()
                        .cloned()
                        .unwrap_or_default(),
                ),
                None => (
                    "callsite",
                    acc.evidence_callsite_id.clone().unwrap_or_default(),
                ),
            };
            // A group's detail (spec §14.3.5 item 3): the dependency routine it
            // enters, its distinct resources' count and the first 10 of them,
            // in resource-id order. Values stay strings. MCP output plan 1d
            // (P2): only a type with resources (a table write or read, an event)
            // states them; the JSON lists every one as `resources[]` beside.
            let has_resources =
                acc.effect_type.starts_with("DB_") || acc.effect_type == "EVENT_PUBLISH";
            let detail = match &acc.group {
                Some((b, resources)) => {
                    let mut d = vec![("boundary".to_string(), b.display.clone())];
                    if has_resources {
                        d.push(("resourceCount".to_string(), resources.len().to_string()));
                        d.push((
                            "resources".to_string(),
                            resources
                                .values()
                                .take(10)
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join(", "),
                        ));
                    }
                    // Writes beyond the boundary whose table is not known: the
                    // resources above are not all the group writes.
                    if acc.group_unresolved > 0 {
                        d.push((
                            "unresolvedResources".to_string(),
                            acc.group_unresolved.to_string(),
                        ));
                    }
                    // B4/L16: a group of commits that raise an error says why.
                    // ENG-09: a group of checked runs' commits says so (its
                    // readers: the ordering flag, its terminal witness).
                    d.extend(
                        acc.detail
                            .iter()
                            .filter(|(k, v)| {
                                k == "commitBehavior"
                                    || (k == "resourceId"
                                        && (v == crate::engine::l4::capability_cone::RUN_COMMIT
                                            || v == crate::engine::l4::capability_cone::WRITE_IN_TRY
                                            || crate::engine::l4::capability_cone::is_error_marker(
                                                v,
                                            )))
                            })
                            .cloned(),
                    );
                    d
                }
                None => acc.detail,
            };
            // B4/L16: a commit's error row never shares an id with an error
            // row of the same place.
            let commit_error = detail.iter().any(|(k, _)| k == "commitBehavior");

            // A kt DB effect's key carries its class (#69 D3), so a kt and an nt
            // write never share an occurrence id; nt keys are unchanged.
            let mut key_effect_type = if acc.effect_type.starts_with("DB_")
                && is_known_temp_state(acc.temp_state.as_ref())
            {
                format!("{}|kt", acc.effect_type)
            } else {
                acc.effect_type.to_string()
            };
            // #246 G-1: a DB_READ key also names its table, so reads of two
            // tables witnessed at one operation keep distinct ids. (The case
            // that showed it, a resource-less RecordRef carrier, is no witness
            // any more: `is_bfs_carrier`.) Write keys stay as they are.
            // #369: so does a row keyed by its originating operation (one
            // operation can write several tables, a RecordRef's).
            if (acc.effect_type == "DB_READ" || no_terminal)
                && let Some((_, r)) = detail.iter().find(|(k, _)| k == "resourceId")
            {
                key_effect_type = format!("{key_effect_type}|{r}");
            }
            if commit_error {
                key_effect_type = format!("{key_effect_type}|commit");
            }
            // ENG-09: a checked run's commit and a `Commit()` behind one
            // crossing are two group rows with one boundary terminal; the
            // run's keeps an id of its own.
            if matches!(acc.effect_type, "COMMIT" | "ERROR_IMPLICIT")
                && detail.iter().any(|(k, v)| {
                    k == "resourceId" && v == crate::engine::l4::capability_cone::RUN_COMMIT
                })
            {
                key_effect_type = format!("{key_effect_type}|run");
            }
            // ENG-10: a try call's refusal error keeps an id of its own.
            if acc.effect_type == "ERROR_IMPLICIT"
                && detail.iter().any(|(k, v)| {
                    k == "resourceId" && v == crate::engine::l4::capability_cone::WRITE_IN_TRY
                })
            {
                key_effect_type = format!("{key_effect_type}|try");
            }
            // ENG-482: so does a `Truncate` error, per marker (a group of them
            // and a plain error group share the crossing's terminal).
            if acc.effect_type == "ERROR_IMPLICIT"
                && let Some((_, m)) = detail.iter().find(|(k, v)| {
                    k == "resourceId" && crate::engine::l4::capability_cone::is_error_marker(v)
                })
            {
                key_effect_type = format!("{key_effect_type}|{m}");
            }
            let (canonical_key, link_signature) = build_canonical_key(
                rid,
                &via_paths,
                terminal_evidence_kind,
                &terminal_evidence_id,
                &key_effect_type,
            );

            let sort_file = acc.evidence.file.clone().unwrap_or_default();
            let sort_line = acc.evidence.line.unwrap_or(0);

            // effectConditionality across ALL pre-capping paths (#8).
            let conditionality = acc.via.conditionality();

            let boundary_group = acc.group.is_some();
            // W2-0a: the group's crossing record. Every group's identity is
            // a boundary edge's, so the record exists whenever rule B made
            // the group.
            let crossing = acc.group.as_ref().and_then(|(b, _)| {
                let c = idx.crossings.get(&b.id).cloned();
                debug_assert!(
                    c.is_some(),
                    "a boundary group's identity is a crossing's: {}",
                    b.id
                );
                c
            });
            // The group's whole resource set, moved (not copied): prove reads it.
            let group_resources: Vec<(String, String)> = acc
                .group
                .map(|(_, resources)| resources.into_iter().collect())
                .unwrap_or_default();
            let rows = if acc.ruled_out {
                &mut ruled_out
            } else {
                &mut effects
            };
            rows.push(DigestEffectResult {
                effect_type: acc.effect_type.to_string(),
                boundary_group,
                detail,
                provenance: acc.provenance,
                evidence: ProjectedEvidence {
                    source_kind: acc.evidence.source_kind,
                    file: acc.evidence.file,
                    line: acc.evidence.line,
                    column: acc.evidence.column,
                    excerpt: acc.evidence.excerpt,
                },
                evidence_operation_id: acc.evidence_operation_id,
                evidence_callsite_id: acc.evidence_callsite_id,
                via_paths: via_paths
                    .into_iter()
                    .map(|p| p.into_iter().map(|h| ProjectedHop { inner: h }).collect())
                    .collect(),
                via_paths_truncated: acc.via.truncated(),
                conditionality,
                fact_id: String::new(), // filled below (after sort, via seenCanonicalKeys)
                fact_subject: acc.fact_subject,
                canonical_key,
                link_signature,
                sort_file,
                sort_line,
                temp_state: acc.temp_state,
                origin_operation_ids: acc.origin_operation_ids.into_iter().collect(),
                scoped_guarantees: Vec::new(),
                group_resources,
                group_resource_ops: acc
                    .group_ops
                    .into_iter()
                    .map(|(r, ops)| (r, ops.map(|s| s.into_iter().collect())))
                    .collect(),
                group_open_states: acc
                    .group_states
                    .into_iter()
                    .filter(|(_, states)| {
                        !states.iter().any(|s| {
                            matches!(s, None | Some(SnapTempState::Known { value: false }))
                        })
                    })
                    .collect(),
                literal_unreachable: false,
                flow_notes: None,
                dead_group_resources: Vec::new(),
                group_resource_paths: Vec::new(),
                group_terminal_path: None,
                own_path: None,
                group_resource_status: Vec::new(),
                crossing,
            });
        }

        sort_effects(&mut effects);

        // Occurrence-build: seenCanonicalKeys (canonicalKey → first occurrenceId).
        let mut seen_canonical_keys: Vec<(String, String)> = Vec::new();
        for eff in effects.iter_mut().chain(&mut ruled_out) {
            let existing = seen_canonical_keys
                .iter()
                .find(|(k, _)| k == &eff.canonical_key);
            let occ_id = if let Some((_, id)) = existing {
                id.clone()
            } else {
                let id = occurrence_id_from_key(&eff.canonical_key, 0);
                seen_canonical_keys.push((eff.canonical_key.clone(), id.clone()));
                id
            };
            eff.fact_id = occ_id;
        }

        // S4: compute_ordering — ALWAYS runs the ordering engine (mirrors TS digestQuery which
        // always calls computeOrdering regardless of whether routineReturnSummaries is provided).
        // return_summaries is forwarded as-is to compute_ordering; when None, the engine
        // degrades gracefully (checkCalleeReturnability → "ok"; errorEscapesChain → false).
        {
            // The ordering engine consumes each effect's conditionality (for
            // COMMIT_ON_SUCCESS_PATH). It is the SAME per-path value already stored on
            // the effect (#17 — the duplicated effect-level closure is gone).
            // `DB_READ` (#246) is not graded: it stays out of the input, keeps
            // empty guarantees, and the graded effects take `scoped` in order.
            let graded = |t: &str| t != "DB_READ";
            let ordering_inputs: Vec<crate::engine::l5::ordering_engine::OrderingEffectInput> =
                effects
                    .iter()
                    .filter(|e| graded(&e.effect_type))
                    .map(|e| {
                        let mut via_paths: Vec<Vec<QueryWitnessHop>> = e
                            .via_paths
                            .iter()
                            .map(|p| p.iter().map(|h| h.inner.clone()).collect())
                            .collect();
                        let mut evidence_callsite_id = e.evidence_callsite_id.clone();
                        // Spec §14.3.5 item 4 (final panel F1-S2): an
                        // event-dispatch boundary group (`ev:`) has no call
                        // site or operation of its own. It is placed at the
                        // call that raises the event (its via path's last
                        // hop), in that caller's frame, so it stays in the
                        // MAY relations; the chain is the prefix before it.
                        if e.boundary_group
                            && e.evidence_operation_id.is_none()
                            && evidence_callsite_id.is_none()
                            && let Some(cs) =
                                via_paths.iter().find_map(|p| p.last()?.callsite_id.clone())
                        {
                            via_paths.retain(|p| {
                                p.last().and_then(|h| h.callsite_id.as_deref()) == Some(cs.as_str())
                            });
                            for p in &mut via_paths {
                                p.pop();
                            }
                            evidence_callsite_id = Some(cs);
                        }
                        crate::engine::l5::ordering_engine::OrderingEffectInput {
                            effect_type: e.effect_type.clone(),
                            evidence_operation_id: e.evidence_operation_id.clone(),
                            evidence_callsite_id,
                            via_paths,
                            via_paths_truncated: e.via_paths_truncated,
                            temp_state: e.temp_state.clone(),
                            occurrence_id: e.fact_id.clone(),
                            conditionality: e.conditionality,
                            boundary: e.boundary_group,
                            // `commit_scope::is_run_commit`, read off the row.
                            run_commit: e.effect_type == "COMMIT"
                                && e.detail.iter().any(|(k, v)| {
                                    k == "resourceId"
                                        && v == crate::engine::l4::capability_cone::RUN_COMMIT
                                }),
                        }
                    })
                    .collect();
            let scoped = crate::engine::l5::ordering_engine::compute_ordering(
                rid,
                &ordering_inputs,
                snap,
                callsite_by_id_str,
                ordering_index,
                return_summaries,
                isolated_event_ids,
            );
            for (eff, sg) in effects
                .iter_mut()
                .filter(|e| graded(&e.effect_type))
                .zip(&scoped)
            {
                eff.scoped_guarantees = sg.clone();
            }
        }

        // The entry-point totals are exact only when every crossing the root
        // can take toward an effect has a row (the ordering-only read renders
        // none, so it skips the check).
        if !ordering_witness_only {
            let rows: BTreeSet<&str> = effects
                .iter()
                .filter_map(|e| e.crossing.as_ref().map(|c| c.id.as_str()))
                .collect();
            if entry_points_partial(rid, idx, carrier_cache, include_reads, &rows) {
                partial_site_types.insert(ENTRY_POINTS);
            }
        }

        // ENG-762 stage (d): the conditional rows, apart from the code rows above. The
        // ordering cell judges code rows only, and its snapshot composes none of them.
        let conditional = (!ordering_witness_only)
            .then(|| snap.configured.conditional(rid))
            .flatten()
            .map(|set| conditional_effects(snap, rid, set, idx))
            .unwrap_or_default();

        Some(DigestEntryResult {
            routine_id: rid.to_string(),
            effects,
            ruled_out,
            partial_site_types: partial_site_types.into_iter().map(str::to_string).collect(),
            literal_dead_sites: Vec::new(),
            literal_narrowed_sites: Vec::new(),
            arm_only_sites: Vec::new(),
            suppressed_commits: suppressed_commits.into_iter().collect(),
            try_root_refusal: false,
            conditional,
            arm_places: Default::default(),
            not_checked: Default::default(),
            lost: Default::default(),
            ops_run: Default::default(),
        })
    }
}

// ===========================================================================
// Reportable roots (ordering-facts.ts isReportableRoutine + roots build).
// ===========================================================================

/// Roots = stable ids of reportable workspace routines, deduped + sorted.
/// `isReportableRoutine` = primary && body_available && !parse_incomplete, where
/// "primary" is THE role rule (`Model::routine_role`, #220).
pub(crate) fn reportable_roots(resolved: &Model) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    for r in &resolved.workspace.routines {
        // A cross-app model (engine-switch S8.0) holds every dependency routine,
        // whose roots no finding can keep (their ordering facts cost a lot of time).
        if resolved.routine_role(r) == crate::program::model::role::Role::Dependency {
            continue;
        }
        if !r.body_available || r.parse_incomplete {
            continue;
        }
        if r.stable_routine_id.is_empty() {
            continue;
        }
        roots.push(r.stable_routine_id.clone());
    }
    // dedupe + sort.
    roots.sort();
    roots.dedup();
    roots
}

// ===========================================================================
// R4-F STABLE PROJECTION — project_r4f_digest_effects.
// Top-level + per-effect key order MIRRORS the al-sem golden EXACTLY.
// ===========================================================================

/// Ordered evidence (SourceAnchorContract) serialize — sourceKind, [file], [line],
/// [column], [excerpt]; "unavailable" emits ONLY sourceKind.
struct EvidenceSer<'a>(&'a ProjectedEvidence);
impl Serialize for EvidenceSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let e = self.0;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("sourceKind", e.source_kind)?;
        if let Some(f) = &e.file {
            map.serialize_entry("file", f)?;
        }
        if let Some(l) = e.line {
            map.serialize_entry("line", &l)?;
        }
        if let Some(c) = e.column {
            map.serialize_entry("column", &c)?;
        }
        if let Some(x) = &e.excerpt {
            map.serialize_entry("excerpt", x)?;
        }
        map.end()
    }
}

/// Ordered detail (Record<string,string>) serialize — insertion order.
struct DetailSer<'a>(&'a [(String, String)]);
impl Serialize for DetailSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

/// Ordered QueryWitnessHop serialize — per-variant V8 field order (= projectHop literal).
/// `.1` is added to every anchor line: `digest` writes 1-based lines
/// ([`crate::engine::line_base::LINE_BASE`]), the R4-F projection the model's 0-based rows.
struct HopSer<'a>(&'a QueryWitnessHop, u32);
impl Serialize for HopSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let h = self.0;
        let anchor_entry =
            |map: &mut S::SerializeMap, a: &Option<HopAnchor>| anchor_entry(map, a, self.1);
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("kind", h.kind)?;
        map.serialize_entry("fromRoutineId", &h.from_routine_id)?;
        map.serialize_entry("fromDisplay", &h.from_display)?;
        if let Some(v) = &h.to_routine_id {
            map.serialize_entry("toRoutineId", v)?;
        }
        if let Some(v) = &h.to_display {
            map.serialize_entry("toDisplay", v)?;
        }
        match h.kind {
            "event-dispatch" => {
                if let Some(v) = &h.event_id {
                    map.serialize_entry("eventId", v)?;
                }
                if let Some(v) = &h.edge_kind {
                    map.serialize_entry("edgeKind", v)?;
                }
            }
            "implicit-trigger" => {
                if let Some(v) = &h.edge_kind {
                    map.serialize_entry("edgeKind", v)?;
                }
                anchor_entry(&mut map, &h.anchor)?;
            }
            "dependency-export" => {
                if let Some(v) = &h.callee_display {
                    map.serialize_entry("calleeDisplay", v)?;
                }
                if let Some(v) = &h.callsite_id {
                    map.serialize_entry("callsiteId", v)?;
                }
                if let Some(v) = &h.target_app_guid {
                    map.serialize_entry("targetAppGuid", v)?;
                }
                if let Some(v) = &h.edge_kind {
                    map.serialize_entry("edgeKind", v)?;
                }
                anchor_entry(&mut map, &h.anchor)?;
            }
            "variable-typed-call" => {
                if let Some(v) = &h.callee_display {
                    map.serialize_entry("calleeDisplay", v)?;
                }
                if let Some(v) = &h.callsite_id {
                    map.serialize_entry("callsiteId", v)?;
                }
                if let Some(v) = &h.edge_kind {
                    map.serialize_entry("edgeKind", v)?;
                }
                if let Some(v) = &h.receiver_type {
                    map.serialize_entry("receiverType", v)?;
                }
                anchor_entry(&mut map, &h.anchor)?;
            }
            "interface-dispatch" => {
                if let Some(v) = &h.callee_display {
                    map.serialize_entry("calleeDisplay", v)?;
                }
                if let Some(v) = &h.callsite_id {
                    map.serialize_entry("callsiteId", v)?;
                }
                if let Some(v) = &h.edge_kind {
                    map.serialize_entry("edgeKind", v)?;
                }
                if let Some(v) = &h.interface_name {
                    map.serialize_entry("interfaceName", v)?;
                }
                if let Some(v) = h.candidate_count {
                    map.serialize_entry("candidateCount", &v)?;
                }
                anchor_entry(&mut map, &h.anchor)?;
            }
            // call / object-run
            _ => {
                if let Some(v) = &h.callee_display {
                    map.serialize_entry("calleeDisplay", v)?;
                }
                if let Some(v) = &h.callsite_id {
                    map.serialize_entry("callsiteId", v)?;
                }
                if let Some(v) = &h.edge_kind {
                    map.serialize_entry("edgeKind", v)?;
                }
                anchor_entry(&mut map, &h.anchor)?;
            }
        }
        map.end()
    }
}

fn anchor_entry<M: serde::ser::SerializeMap>(
    map: &mut M,
    anchor: &Option<HopAnchor>,
    line_offset: u32,
) -> Result<(), M::Error> {
    if let Some(a) = anchor {
        map.serialize_entry("anchor", &AnchorSer(a, line_offset))?;
    }
    Ok(())
}

/// A hop anchor; `.1` is added to its line (see [`HopSer`]).
struct AnchorSer<'a>(&'a HopAnchor, u32);
impl Serialize for AnchorSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let a = self.0;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("sourceKind", "source")?;
        map.serialize_entry("file", &a.file)?;
        if let Some(l) = a.line {
            map.serialize_entry("line", &(l + self.1))?;
        }
        if let Some(c) = a.column {
            map.serialize_entry("column", &c)?;
        }
        map.end()
    }
}

/// Public helper for digest_cli: convert a `QueryWitnessHop` to a `serde_json::Value`
/// using the same field ordering as `HopSer`. Used by `project_digest_document`, so
/// its anchor line is 1-based (`lineBase: 1`).
pub fn hop_to_json_value(hop: &QueryWitnessHop) -> serde_json::Value {
    serde_json::to_value(HopSer(hop, crate::engine::line_base::LINE_BASE))
        .unwrap_or(serde_json::Value::Null)
}

/// Ordered effect serialize — FIXED key order: type, detail, provenance, evidence,
/// [evidenceOperationId], [evidenceCallsiteId], viaPaths, viaPathsTruncated, factId,
/// canonicalKey, linkSignature.
struct EffectSer<'a>(&'a DigestEffectResult);
impl Serialize for EffectSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let e = self.0;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("type", &e.effect_type)?;
        map.serialize_entry("detail", &DetailSer(&e.detail))?;
        map.serialize_entry("provenance", e.provenance)?;
        map.serialize_entry("evidence", &EvidenceSer(&e.evidence))?;
        if let Some(op) = &e.evidence_operation_id {
            map.serialize_entry("evidenceOperationId", op)?;
        }
        if let Some(cs) = &e.evidence_callsite_id {
            map.serialize_entry("evidenceCallsiteId", cs)?;
        }
        // viaPaths: Vec<Vec<ProjectedHop>>.
        let via: Vec<Vec<HopSer>> = e
            .via_paths
            .iter()
            .map(|p| p.iter().map(|h| HopSer(&h.inner, 0)).collect())
            .collect();
        map.serialize_entry("viaPaths", &via)?;
        map.serialize_entry("viaPathsTruncated", &e.via_paths_truncated)?;
        map.serialize_entry("factId", &e.fact_id)?;
        map.serialize_entry("canonicalKey", &e.canonical_key)?;
        map.serialize_entry("linkSignature", &e.link_signature)?;
        map.end()
    }
}

struct EntrySer<'a>(&'a DigestEntryResult);
impl Serialize for EntrySer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let e = self.0;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("routineId", &e.routine_id)?;
        let effs: Vec<EffectSer> = e.effects.iter().map(EffectSer).collect();
        map.serialize_entry("effects", &effs)?;
        map.end()
    }
}

struct ProjectionSer<'a> {
    fixture_name: &'a str,
    entries: &'a [DigestEntryResult],
}
impl Serialize for ProjectionSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("fixtureName", self.fixture_name)?;
        map.serialize_entry("entryCount", &self.entries.len())?;
        let entries: Vec<EntrySer> = self.entries.iter().map(EntrySer).collect();
        map.serialize_entry("entries", &entries)?;
        map.end()
    }
}

/// Compute the per-root digest effects for a resolved source-only workspace
/// (S3 path — NO ordering engine; scopedGuarantees stay empty). Code rows only, as its R4-F
/// projection lists: `conditional` (ENG-762) is empty here whatever the root may do.
pub fn compute_digest_effects(resolved: &Model) -> Vec<DigestEntryResult> {
    let mut snap = compose_snapshot(resolved);
    snap.set_conditional(HashMap::new());
    let roots = reportable_roots(resolved);
    digest_query(&snap, &roots, None, None, false)
}

/// Compute the per-root digest effects WITH S4 ordering (scopedGuarantees attached).
/// Mirrors `computeOrderingFacts`: composeSnapshot + computeReturnSummaries +
/// isolatedEventIds + digestQuery(order:false).
///
/// Used by R4-F tests and any caller that needs summaries. For the CLI-B digest pipeline
/// use `compute_digest_effects_cli` instead (matches TS `runDigestPipeline` which does
/// NOT pass routineReturnSummaries to digestQuery). Code rows only, as
/// [`compute_digest_effects`].
pub fn compute_digest_effects_with_ordering(resolved: &Model) -> Vec<DigestEntryResult> {
    let mut snap = compose_snapshot(resolved);
    snap.set_conditional(HashMap::new());
    let roots = reportable_roots(resolved);
    let summaries = crate::engine::return_summary::compute_return_summaries(
        &resolved.workspace.routines,
        Some(&resolved.workspace.objects),
    );
    let isolated = crate::program::model::events::isolated_event_ids(&resolved.workspace.routines);
    let isolated_opt = if isolated.is_empty() {
        None
    } else {
        Some(&isolated)
    };
    digest_query(&snap, &roots, Some(&summaries), isolated_opt, false)
}

/// Like [`compute_digest_effects_with_ordering`], but restricted to the roots whose
/// capability cone carries an IO/UI effect (op → `HTTP` / `FILE` / `UI_CONFIRM` /
/// `UI_MESSAGE` / `UI_WINDOW_OPEN`). Every ordering label
/// [`is_relevant_label`](crate::engine::l5::ordering_facts) gates on an io-occurrence
/// of exactly one of those types, so a root with NO such effect in its cone produces
/// ZERO ordering facts. Skipping those roots BEFORE the (expensive) per-effect witness
/// reconstruction is behavior-IDENTICAL for `compute_ordering_facts` (which only
/// retains non-empty fact sets) while collapsing the witness-reconstruction work from
/// "every reportable root" down to "roots that actually do IO/UI". The general
/// `compute_digest_effects_with_ordering` (consumed by the R4-F digest/scoped-guarantee
/// projections) is left unfiltered so those projections are unaffected.
///
/// Each root's entry goes through `reduce` on the worker that built it (see
/// [`digest_query_with`]); results are in sorted-root order.
pub fn compute_digest_effects_for_ordering_with<T: Send>(
    resolved: &Model,
    reduce: impl Fn(DigestEntryResult) -> T + Sync,
) -> Vec<T> {
    let snap = {
        let _s = crate::engine::perf_trace::span("ordering", "ordering.compose_snapshot");
        compose_snapshot(resolved)
    };
    compute_digest_effects_for_ordering_over(&snap, resolved, reduce)
}

/// [`compute_digest_effects_for_ordering_with`] over a given tree (#160 step 6:
/// the step-6 probe reads it over the cone-graph tree).
pub(crate) fn compute_digest_effects_for_ordering_over<T: Send>(
    snap: &CapabilitySnapshot,
    resolved: &Model,
    reduce: impl Fn(DigestEntryResult) -> T + Sync,
) -> Vec<T> {
    use crate::engine::perf_trace as pt;
    let all_roots = reportable_roots(resolved);

    // Per the 5 ordering labels (`is_relevant_label`), a root can produce an ordering
    // fact ONLY if its cone carries the label's ingredients. Re-derived from the spec
    // §4.2 grading table: FOUR labels (WRITE_PENDING_AT_EXTERNAL_IO,
    // EXTERNAL_IO_BEFORE_COMMIT, IO_BEFORE_ESCAPING_ERROR, EXTERNAL_IO_IN_EVENT_SUBSCRIBER_TXN)
    // require an EXTERNAL IO (HTTP/FILE); the FIFTH (WRITE_PENDING_AT_UI) requires a
    // window-opening UI sink (UI_*) AND a pending DB write (INSERT/MODIFY/DELETE). So a
    // root keeps iff its cone has `external-io` OR (`ui-sink` AND `db-write`). All other
    // roots produce EMPTY ordering facts, so skipping their (expensive) witness
    // reconstruction is behavior-identical for `compute_ordering_facts` (which only
    // retains non-empty fact sets). `capability_facts` includes INHERITED facts
    // (subject = the cone owner) with the original op preserved, so cone presence is a
    // flat lookup. A correct SUPERSET of the producing-root set (ingredient presence,
    // not order — the engine still decides the actual order).
    let all_roots_len = all_roots.len();
    let roots = ordering_kept_roots(snap, all_roots);
    pt::counter("ordering.roots_all", all_roots_len as u64);
    pt::counter("ordering.roots_kept", roots.len() as u64);
    pt::counter(
        "ordering.capability_facts",
        snap.capability_facts.len() as u64,
    );

    let summaries = {
        let _s = pt::span("ordering", "ordering.return_summaries");
        crate::engine::return_summary::compute_return_summaries(
            &resolved.workspace.routines,
            Some(&resolved.workspace.objects),
        )
    };
    let isolated = crate::program::model::events::isolated_event_ids(&resolved.workspace.routines);
    let isolated_opt = if isolated.is_empty() {
        None
    } else {
        Some(&isolated)
    };
    let _s = pt::span("ordering", "ordering.digest_query");
    digest_query_with(
        snap,
        &roots,
        Some(&summaries),
        isolated_opt,
        true,
        false,
        BoundaryMode::On,
        reduce,
    )
}

/// The roots of `all_roots` whose cone carries an ordering ingredient: an
/// external IO, or a UI sink and a DB write (the filter documented in
/// [`compute_digest_effects_for_ordering_over`]).
pub(crate) fn ordering_kept_roots(
    snap: &CapabilitySnapshot,
    all_roots: Vec<String>,
) -> Vec<String> {
    let mut ext_io: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut ui_sink: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut db_write: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for f in &snap.capability_facts {
        // `effect_type_of`, not `map_op`: the same type the engine grades (G15).
        match effect_type_of(f) {
            Some("HTTP") | Some("FILE") => {
                ext_io.insert(f.subject());
            }
            Some("UI_CONFIRM") | Some("UI_MESSAGE") | Some("UI_WINDOW_OPEN") => {
                ui_sink.insert(f.subject());
            }
            Some("DB_INSERT") | Some("DB_MODIFY") | Some("DB_DELETE") => {
                db_write.insert(f.subject());
            }
            _ => {}
        }
    }
    all_roots
        .into_iter()
        .filter(|r| {
            let r = r.as_str();
            ext_io.contains(r) || (ui_sink.contains(r) && db_write.contains(r))
        })
        .collect()
}

/// Compute the per-root digest effects for the CLI-B digest pipeline.
///
/// Mirrors TS `runDigestPipeline → digestQuery({order:false})` exactly: S4 ordering
/// is computed but `routineReturnSummaries` is NOT passed (the TS CLI path doesn't
/// pass them, so `errorEscapesChain` always returns false and `IO_BEFORE_ESCAPING_ERROR`
/// / any error-escape-based labels never fire from this path).
///
/// `only`: compute entries for these roots alone (still only reportable ones).
/// Each root's pass is independent of the others (see `digest_query_with`), so
/// this changes no entry; `alsem digest` passes its changed roots (#66).
/// `include_reads`: digest's `--include-reads` (#246), table reads as `DB_READ`.
pub fn compute_digest_effects_cli(
    snap: &CapabilitySnapshot,
    resolved: &Model,
    only: Option<&[String]>,
    include_reads: bool,
) -> Vec<DigestEntryResult> {
    compute_digest_effects_cli_in(snap, resolved, only, include_reads, BoundaryMode::On)
}

/// Every routine [`compute_digest_effects_cli_in`] computes an entry for
/// when named in `only`: the reportable roots, and (G31) a dependency
/// routine with a body. A streamed read
/// ([`crate::engine::l5::digest_cli::digest_effects_chunks`]) filters each
/// batch by it, once per tree instead of once per batch.
pub(crate) fn root_set(resolved: &Model) -> std::collections::HashSet<String> {
    let mut set: std::collections::HashSet<String> =
        reportable_roots(resolved).into_iter().collect();
    set.extend(
        resolved
            .workspace
            .routines
            .iter()
            .filter(|r| {
                resolved.routine_role(r) == crate::program::model::role::Role::Dependency
                    && r.body_available
                    && !r.parse_incomplete
            })
            .map(|r| r.stable_routine_id.clone()),
    );
    set
}

/// [`compute_digest_effects_cli`] under `boundary`: the read applies the
/// tree's rule B (`On`) or none (`Off`), the tree untouched.
pub fn compute_digest_effects_cli_in(
    snap: &CapabilitySnapshot,
    resolved: &Model,
    only: Option<&[String]>,
    include_reads: bool,
    boundary: BoundaryMode,
) -> Vec<DigestEntryResult> {
    let mut roots = reportable_roots(resolved);
    if let Some(only) = only {
        let only: std::collections::HashSet<&str> = only.iter().map(String::as_str).collect();
        roots.retain(|r| only.contains(r.as_str()));
        // G31: a DEPENDENCY routine named as a root is one too: the reportable
        // roots leave every dependency routine out (no finding keeps one), not
        // one a caller asks for by id.
        roots.extend(
            resolved
                .workspace
                .routines
                .iter()
                .filter(|r| {
                    only.contains(r.stable_routine_id.as_str())
                        && resolved.routine_role(r) == crate::program::model::role::Role::Dependency
                        && r.body_available
                        && !r.parse_incomplete
                })
                .map(|r| r.stable_routine_id.clone()),
        );
        roots.sort();
        roots.dedup();
    }
    let isolated = crate::program::model::events::isolated_event_ids(&resolved.workspace.routines);
    let isolated_opt = if isolated.is_empty() {
        None
    } else {
        Some(&isolated)
    };
    // No routineReturnSummaries — matches TS runDigestPipeline behavior.
    digest_query_reads(
        snap,
        &roots,
        None,
        isolated_opt,
        false,
        include_reads,
        boundary,
    )
}

/// Project the R4-F digest-effects differential document, PRETTY-serialized with a
/// trailing newline (the exact on-disk golden form).
pub fn project_r4f_digest_effects(resolved: &Model, fixture_name: &str) -> String {
    let entries = compute_digest_effects(resolved);
    let doc = ProjectionSer {
        fixture_name,
        entries: &entries,
    };
    let mut s =
        serde_json::to_string_pretty(&doc).expect("serialize R4-F digest-effects projection");
    s.push('\n');
    s
}

// ===========================================================================
// R4-F STABLE PROJECTION — project_r4f_scoped_guarantees (Stage-4).
// Per-ScopedGuarantee key order (FIXED, the al-sem golden shape): label, scope,
// [writeOccurrenceId], [commitOccurrenceId], [ioOccurrenceId], [returnOccurrenceId],
// supportingEdgeIds, [commitEffectiveness], interveningBoundary, validForRefutation.
// Effects with no relevant scopedGuarantees are DROPPED; entries with no remaining
// effects are DROPPED (negatives → entryCount 0).
// ===========================================================================

fn is_relevant_label(label: &str) -> bool {
    matches!(
        label,
        "WRITE_PENDING_AT_EXTERNAL_IO"
            | "EXTERNAL_IO_BEFORE_COMMIT"
            | "WRITE_PENDING_AT_UI"
            | "IO_BEFORE_ESCAPING_ERROR"
            | "EXTERNAL_IO_IN_EVENT_SUBSCRIBER_TXN"
    )
}

struct ScopedGuaranteeSer<'a>(&'a crate::engine::l5::ordering_engine::ScopedGuarantee);
impl Serialize for ScopedGuaranteeSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let g = self.0;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("label", g.label)?;
        map.serialize_entry("scope", g.scope)?;
        if let Some(v) = &g.write_occurrence_id {
            map.serialize_entry("writeOccurrenceId", v)?;
        }
        if let Some(v) = &g.commit_occurrence_id {
            map.serialize_entry("commitOccurrenceId", v)?;
        }
        if let Some(v) = &g.io_occurrence_id {
            map.serialize_entry("ioOccurrenceId", v)?;
        }
        if let Some(v) = &g.return_occurrence_id {
            map.serialize_entry("returnOccurrenceId", v)?;
        }
        map.serialize_entry("supportingEdgeIds", &g.supporting_edge_ids)?;
        if let Some(v) = g.commit_effectiveness {
            map.serialize_entry("commitEffectiveness", v)?;
        }
        map.serialize_entry("interveningBoundary", g.intervening_boundary)?;
        map.serialize_entry("validForRefutation", &g.valid_for_refutation)?;
        map.end()
    }
}

struct ScopedEffectSer<'a> {
    fact_id: &'a str,
    effect_type: &'a str,
    guarantees: Vec<&'a crate::engine::l5::ordering_engine::ScopedGuarantee>,
}
impl Serialize for ScopedEffectSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("factId", self.fact_id)?;
        map.serialize_entry("type", self.effect_type)?;
        let sgs: Vec<ScopedGuaranteeSer> = self
            .guarantees
            .iter()
            .map(|g| ScopedGuaranteeSer(g))
            .collect();
        map.serialize_entry("scopedGuarantees", &sgs)?;
        map.end()
    }
}

struct ScopedEntrySer<'a> {
    routine_id: &'a str,
    effects: Vec<ScopedEffectSer<'a>>,
}
impl Serialize for ScopedEntrySer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("routineId", self.routine_id)?;
        map.serialize_entry("effects", &self.effects)?;
        map.end()
    }
}

struct ScopedProjectionSer<'a> {
    fixture_name: &'a str,
    entries: Vec<ScopedEntrySer<'a>>,
}
impl Serialize for ScopedProjectionSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("fixtureName", self.fixture_name)?;
        map.serialize_entry("entryCount", &self.entries.len())?;
        map.serialize_entry("entries", &self.entries)?;
        map.end()
    }
}

/// Project the R4-F scoped-guarantees differential document, PRETTY-serialized with
/// a trailing newline (the exact on-disk golden form).
pub fn project_r4f_scoped_guarantees(resolved: &Model, fixture_name: &str) -> String {
    let entries = compute_digest_effects_with_ordering(resolved);

    // Drop effects with no relevant scopedGuarantees; drop entries with no effects.
    let mut out_entries: Vec<ScopedEntrySer> = Vec::new();
    for entry in &entries {
        let mut out_effects: Vec<ScopedEffectSer> = Vec::new();
        for eff in &entry.effects {
            let relevant: Vec<&crate::engine::l5::ordering_engine::ScopedGuarantee> = eff
                .scoped_guarantees
                .iter()
                .filter(|g| is_relevant_label(g.label))
                .collect();
            if relevant.is_empty() {
                continue;
            }
            out_effects.push(ScopedEffectSer {
                fact_id: &eff.fact_id,
                effect_type: &eff.effect_type,
                guarantees: relevant,
            });
        }
        if out_effects.is_empty() {
            continue;
        }
        out_entries.push(ScopedEntrySer {
            routine_id: &entry.routine_id,
            effects: out_effects,
        });
    }

    let doc = ScopedProjectionSer {
        fixture_name,
        entries: out_entries,
    };
    let mut s =
        serde_json::to_string_pretty(&doc).expect("serialize R4-F scoped-guarantees projection");
    s.push('\n');
    s
}

// ===========================================================================
// cli-b/b3 PUBLIC FINGERPRINT-QUERY API
//
// Owned public versions of the internal borrowed structs, plus wrapper
// functions that the `fingerprint_query` module consumes.  Internal structs
// remain private so the digest-own tests don't change.
// ===========================================================================

/// Terminal hop info for human rendering — extracted from the internal
/// `WitnessHop::Terminal` that `project_path` drops from `query_hops`.
#[derive(Debug, Clone)]
pub struct TerminalHopInfo {
    /// "operation" | "callsite" | "synthetic"
    pub evidence_kind: String,
    pub display_text: String,
    pub source_file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// Human-renderable hop — carries the EXACT fields `formatHop`
/// (format-fingerprint.ts:270) reads off the RAW `WitnessHop` (which the JSON
/// projection drops, e.g. `event-dispatch` → the SHORT `eventDisplay`, not the
/// full `event_id`; `implicit-trigger` → `triggerKind`). The human renderer
/// must consume THIS, not the projected `QueryWitnessHop`.
#[derive(Debug, Clone)]
pub enum HumanHop {
    Call {
        routine_display: String,
        callee_display: String,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    ObjectRun {
        routine_display: String,
        target_display: Option<String>,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    EventDispatch {
        /// SHORT name (`eventDisplayById.get(eid) ?? eid`), NOT the full event_id.
        event_display: String,
    },
    VariableTypedCall {
        routine_display: String,
        receiver_type: String,
        callee_display: Option<String>,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    InterfaceDispatch {
        routine_display: String,
        interface_name: String,
        candidate_count: usize,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// #96 D5: a record operation firing trigger `trigger_kind`, anchored at the
    /// operation.
    ImplicitTrigger {
        routine_display: String,
        trigger_kind: String,
        source_file: Option<String>,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// ENG-691: the test runner running the test's handler `routine_display`.
    TestHandler { routine_display: String },
}

/// Map a raw non-terminal `WitnessHop` → `HumanHop` (terminals → None; they are
/// rendered separately via `TerminalHopInfo`). Carries the SHORT `event_display`
/// for event-dispatch hops, which the JSON projection discards.
fn raw_hop_to_human(hop: &WitnessHop) -> Option<HumanHop> {
    match hop {
        WitnessHop::Call {
            routine_display,
            callee_display,
            source_file,
            line,
            column,
            ..
        } => Some(HumanHop::Call {
            routine_display: routine_display.clone(),
            callee_display: callee_display.clone(),
            source_file: source_file.clone(),
            line: *line,
            column: *column,
        }),
        WitnessHop::ObjectRun {
            routine_display,
            target_display,
            source_file,
            line,
            column,
            ..
        } => Some(HumanHop::ObjectRun {
            routine_display: routine_display.clone(),
            target_display: target_display.clone(),
            source_file: source_file.clone(),
            line: *line,
            column: *column,
        }),
        WitnessHop::EventDispatch { event_display, .. } => Some(HumanHop::EventDispatch {
            event_display: event_display.clone(),
        }),
        WitnessHop::VariableTypedCall {
            routine_display,
            receiver_type,
            callee_display,
            source_file,
            line,
            column,
            ..
        } => Some(HumanHop::VariableTypedCall {
            routine_display: routine_display.clone(),
            receiver_type: receiver_type.clone(),
            callee_display: callee_display.clone(),
            source_file: source_file.clone(),
            line: *line,
            column: *column,
        }),
        WitnessHop::InterfaceDispatch {
            routine_display,
            interface_name,
            candidate_count,
            source_file,
            line,
            column,
            ..
        } => Some(HumanHop::InterfaceDispatch {
            routine_display: routine_display.clone(),
            interface_name: interface_name.clone(),
            candidate_count: *candidate_count,
            source_file: source_file.clone(),
            line: *line,
            column: *column,
        }),
        WitnessHop::ImplicitTrigger {
            routine_display,
            trigger_kind,
            source_file,
            line,
            column,
            ..
        } => Some(HumanHop::ImplicitTrigger {
            routine_display: routine_display.clone(),
            trigger_kind: trigger_kind.clone(),
            source_file: source_file.clone(),
            line: *line,
            column: *column,
        }),
        WitnessHop::TestHandler {
            routine_display, ..
        } => Some(HumanHop::TestHandler {
            routine_display: routine_display.clone(),
        }),
        WitnessHop::PlatformEvent { event_display, .. } => Some(HumanHop::EventDispatch {
            event_display: event_display.clone(),
        }),
        WitnessHop::Terminal { .. } => None,
    }
}

/// Public projected path: a sequence of `QueryWitnessHop` values (terminal
/// hops dropped by `project_path`) PLUS the raw-derived human hops and the
/// optional terminal for human display.
#[derive(Debug, Clone)]
pub struct ProjectedPath {
    pub query_hops: Vec<QueryWitnessHop>,
    /// Human-renderable hops (raw-derived; NOT used in JSON). Parallel to the
    /// non-terminal raw hops.
    pub human_hops: Vec<HumanHop>,
    /// Terminal hop (if any) for human rendering only. NOT included in JSON output.
    pub terminal_hop: Option<TerminalHopInfo>,
    /// Rule B (#160 step 9 S9-2, O9-24): the boundary this path was cut at,
    /// from its last edge; `None` on the cut and on a path that ends at a carrier.
    pub boundary: Option<PathBoundary>,
}

/// A witness path's rule-B boundary, one form per boundary kind: a call
/// (`cs:<callsite>`), an implicit trigger (`op:<operation>`) or an event
/// dispatch (`ev:<event>`). The anchor is the terminal hop's: the call site,
/// the firing operation (else the edge's own anchor) or the publish site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathBoundary {
    pub kind: PathBoundaryKind,
    /// The boundary identity (`cs:` / `op:` / `ev:` prefixed).
    pub id: String,
    /// The callsite, operation or event id the identity names.
    pub target: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// The three rule-B boundary kinds; a new kind is a compile error at every
/// match, never a silent fall-through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathBoundaryKind {
    Call,
    Trigger,
    Event,
}

impl PathBoundaryKind {
    /// The JSON `kind` value.
    pub fn as_str(self) -> &'static str {
        match self {
            PathBoundaryKind::Call => "call",
            PathBoundaryKind::Trigger => "trigger",
            PathBoundaryKind::Event => "event",
        }
    }
}

impl PathBoundary {
    /// The JSON key of [`PathBoundary::target`] for this kind.
    pub fn target_key(&self) -> &'static str {
        match self.kind {
            PathBoundaryKind::Call => "callsiteId",
            PathBoundaryKind::Trigger => "operationId",
            PathBoundaryKind::Event => "eventId",
        }
    }
}

/// [`PathBoundary`] of boundary `b`, anchored at the path's terminal hop.
fn path_boundary(b: &BoundaryEnd, terminal: Option<&WitnessHop>) -> PathBoundary {
    // Every boundary identity is `cs:`, `op:` or `ev:` (`boundary_terminal`).
    let (kind, target) = if let Some(t) = b.id.strip_prefix("cs:") {
        (PathBoundaryKind::Call, t)
    } else if let Some(t) = b.id.strip_prefix("op:") {
        (PathBoundaryKind::Trigger, t)
    } else if let Some(t) = b.id.strip_prefix("ev:") {
        (PathBoundaryKind::Event, t)
    } else {
        unreachable!("a boundary identity with no cs:/op:/ev: prefix: {}", b.id)
    };
    let (file, line, column) = match terminal {
        Some(WitnessHop::Terminal {
            source_file,
            line,
            column,
            ..
        }) => (source_file.clone(), *line, *column),
        _ => (None, None, None),
    };
    PathBoundary {
        kind,
        id: b.id.clone(),
        target: target.to_string(),
        file,
        line,
        column,
    }
}

/// Public per-witness diagnostic (mirrors al-sem `WitnessDiagnostic`).
#[derive(Debug, Clone)]
pub struct WitnessDiagnosticPub {
    pub kind: String,
    pub detail: Option<String>,
}

/// Public outcome of witness reconstruction (al-sem `reconstructWitnessPaths`
/// return type).
pub struct WitnessOutcomePub {
    /// Projected paths (terminal hops already stripped by `project_path`).
    pub paths: Vec<ProjectedPath>,
    pub truncated: bool,
    /// True when the BFS exceeded MAX_STATES (graph too large for full traversal).
    pub incomplete: bool,
    pub diagnostics: Vec<WitnessDiagnosticPub>,
}

/// Owned public version of the internal `FingerprintIndexes`.
/// The per-routine maps are cloned; the three #69 D3 fields (the solve, the
/// typed edges, the fact table) are BORROWED from the snapshot — they are the
/// graph-sized parts, and the proofs' edge/fact indexes must stay the same
/// allocations the snapshot owns.
pub struct FingerprintIndexesPub<'a> {
    pub stable_id_to_display: HashMap<String, String>,
    pub routine_display_by_id: HashMap<String, String>,
    pub outgoing_edges: HashMap<String, Vec<SnapshotGraphEdge>>,
    /// Per-subject capability facts (direct ∪ inherited), source order preserved.
    pub facts_by_routine: HashMap<String, Vec<crate::engine::l5::snapshot::SnapshotCapabilityFact>>,
    pub direct_facts_by_routine:
        HashMap<String, Vec<crate::engine::l5::snapshot::SnapshotCapabilityFact>>,
    pub coverage_by_routine: HashMap<String, crate::engine::l5::snapshot::SnapshotCoverageRecord>,
    pub callsite_by_id: HashMap<String, crate::engine::l5::snapshot::SnapshotCallsiteEvidence>,
    pub operation_by_id: HashMap<String, crate::engine::l5::snapshot::SnapshotOperationEvidence>,
    pub event_display_by_id: HashMap<String, String>,
    /// #69 D3: the snapshot's producer solve, the typed edges its links index
    /// and the facts its states index — so fingerprint's witnesses take the
    /// same proofs digest's do.
    pub pd_solution: &'a PdArena,
    pub typed_edges: &'a [SnapshotGraphEdge],
    pub capability_facts: &'a [crate::engine::l5::snapshot::SnapshotCapabilityFact],
    /// Rule B (spec §14.3.5; #160 step 9 S9-2): the snapshot's boundary, `None`
    /// on the cut, and the identities that enter several dependency routines.
    pub boundary: Option<&'a crate::engine::l5::snapshot::BoundaryRule>,
    pub boundary_displays: HashMap<String, String>,
    /// Rule B's crossings by boundary identity (MCP output wave 2, W2-0a).
    pub crossings: HashMap<String, Arc<Crossing>>,
}

/// Build the public fingerprint indexes from a `CapabilitySnapshot`.
/// Mirrors `buildFingerprintIndexes` (indexes.ts) but returns owned data.
pub fn build_fingerprint_indexes_pub(snap: &CapabilitySnapshot) -> FingerprintIndexesPub<'_> {
    let private = build_fingerprint_indexes(snap);
    FingerprintIndexesPub {
        stable_id_to_display: private.stable_id_to_display,
        routine_display_by_id: private.routine_display_by_id,
        outgoing_edges: private
            .outgoing_edges
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().cloned().collect()))
            .collect(),
        facts_by_routine: private
            .facts_by_routine
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().cloned().collect()))
            .collect(),
        direct_facts_by_routine: private
            .direct_facts_by_routine
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().cloned().collect()))
            .collect(),
        coverage_by_routine: private
            .coverage_by_routine
            .into_iter()
            .map(|(k, v)| (k, v.clone()))
            .collect(),
        callsite_by_id: private
            .callsite_by_id
            .into_iter()
            .map(|(k, v)| (k, v.clone()))
            .collect(),
        operation_by_id: private
            .operation_by_id
            .into_iter()
            .map(|(k, v)| (k, v.clone()))
            .collect(),
        event_display_by_id: private.event_display_by_id,
        pd_solution: &snap.pd_solution,
        typed_edges: &snap.typed_edges,
        capability_facts: &snap.capability_facts,
        boundary: private.boundary,
        boundary_displays: private.boundary_displays,
        crossings: private.crossings,
    }
}

/// Adapter: convert a `FingerprintIndexesPub` to a borrowed `FingerprintIndexes`
/// usable by the internal witness BFS helpers.
fn pub_idx_as_private<'i>(idx: &'i FingerprintIndexesPub<'_>) -> FingerprintIndexes<'i> {
    // Build incoming_edges (reverse graph) from outgoing_edges — mirrors what
    // `build_fingerprint_indexes` does from `typed_edges`.  `FingerprintIndexesPub`
    // stores owned `SnapshotGraphEdge` values so we derive `to` from each edge.
    let mut incoming_edges: HashMap<String, Vec<String>> = HashMap::new();
    for (from, edges) in &idx.outgoing_edges {
        for edge in edges {
            if let Some(to) = edge_to(edge) {
                incoming_edges
                    .entry(to.to_string())
                    .or_default()
                    .push(from.clone());
            }
        }
    }

    FingerprintIndexes {
        stable_id_to_display: idx.stable_id_to_display.clone(),
        routine_display_by_id: idx.routine_display_by_id.clone(),
        outgoing_edges: idx
            .outgoing_edges
            .iter()
            .map(|(k, v)| (k.clone(), v.iter().collect()))
            .collect(),
        incoming_edges,
        facts_by_routine: idx
            .facts_by_routine
            .iter()
            .map(|(k, v)| (k.clone(), v.iter().collect()))
            .collect(),
        direct_facts_by_routine: idx
            .direct_facts_by_routine
            .iter()
            .map(|(k, v)| (k.clone(), v.iter().collect()))
            .collect(),
        direct_facts_by_op_kind: {
            let mut m: HashMap<(String, String), Vec<&Fact>> = HashMap::new();
            for v in idx.direct_facts_by_routine.values() {
                for f in v {
                    m.entry((f.op().to_string(), f.resource_kind().to_string()))
                        .or_default()
                        .push(f);
                }
            }
            m
        },
        coverage_by_routine: idx
            .coverage_by_routine
            .iter()
            .map(|(k, v)| (k.clone(), v))
            .collect(),
        callsite_by_id: idx
            .callsite_by_id
            .iter()
            .map(|(k, v)| (k.clone(), v))
            .collect(),
        operation_by_id: idx
            .operation_by_id
            .iter()
            .map(|(k, v)| (k.clone(), v))
            .collect(),
        event_display_by_id: idx.event_display_by_id.clone(),
        pd: idx.pd_solution,
        typed_edges: idx.typed_edges,
        capability_facts: idx.capability_facts,
        boundary: idx.boundary,
        boundary_displays: idx.boundary_displays.clone(),
        crossings: idx.crossings.clone(),
        // ENG-762: `idx` was built from the code walk's maps already; no conditional rows
        // are read through it.
        configured_edges: None,
        configured_out: FxHashMap::default(),
        configured_direct: HashMap::new(),
    }
}

/// The witness's index over a [`FingerprintIndexesPub`], built once per query
/// (it borrows the edges and facts, so a root's [`HopCache`] and [`DagCache`]
/// can outlive one call).
pub struct WitnessIndex<'a>(FingerprintIndexes<'a>);

pub fn witness_index<'a>(idx: &'a FingerprintIndexesPub<'_>) -> WitnessIndex<'a> {
    WitnessIndex(pub_idx_as_private(idx))
}

/// `reconstructWitnessPaths` with a caller-supplied cap (mirrors the `witnessLimit`
/// parameter).  Returns projected paths — terminal hops are stripped by `project_path`.
/// Also tracks `incomplete` (a limit hit) and emits a `path-limit-reached`
/// diagnostic when `truncated`. `hop_cache` and `dag_cache` are the root's: the
/// caller holds one pair per root across its facts (spec §14.3.1 item 3);
/// `carrier_cache` may be shared by every root of the query, as digest shares
/// one (final panel F1-C8).
pub fn reconstruct_witness_paths_pub<'i>(
    root_id: &str,
    fact: &crate::engine::l5::snapshot::SnapshotCapabilityFact,
    idx: &'i WitnessIndex<'_>,
    cap: usize,
    hop_cache: &mut HopCache<'i>,
    dag_cache: &mut DagCache<'i>,
    carrier_cache: &CarrierCache<'i>,
) -> WitnessOutcomePub {
    let private_idx = &idx.0;
    let root_display = private_idx
        .routine_display_by_id
        .get(root_id)
        .cloned()
        .unwrap_or_else(|| root_id.to_string());

    let outcome = reconstruct_witness_paths(
        root_id,
        fact,
        private_idx,
        cap,
        hop_cache,
        dag_cache,
        carrier_cache,
    );

    // Project paths: strip terminal hops into query_hops; preserve terminal
    // separately for human rendering.
    let projected: Vec<ProjectedPath> = outcome
        .paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let query_hops = project_path(p, root_id, &root_display, private_idx);
            // Rule B: `ends[i]` is the boundary `paths[i]` was cut at (empty off
            // rule B), each path its own (O9-24).
            let boundary = outcome
                .ends
                .get(i)
                .and_then(Option::as_ref)
                .map(|b| path_boundary(b, p.hops.last().map(|h| &**h)));
            // Human hops: the RAW non-terminal hops, carrying short eventDisplay etc.
            let human_hops: Vec<HumanHop> =
                p.hops.iter().filter_map(|h| raw_hop_to_human(h)).collect();
            // Extract the terminal hop (always the last hop in a WitnessPath, if any).
            let terminal_hop = p.hops.last().map(|h| &**h).and_then(|last| {
                if let WitnessHop::Terminal {
                    evidence_kind,
                    display_text,
                    source_file,
                    line,
                    column,
                    ..
                } = last
                {
                    Some(TerminalHopInfo {
                        evidence_kind: match evidence_kind {
                            TerminalKind::Operation => "operation".to_string(),
                            TerminalKind::Callsite => "callsite".to_string(),
                            TerminalKind::Synthetic => "synthetic".to_string(),
                        },
                        display_text: display_text.clone(),
                        source_file: source_file.clone(),
                        line: *line,
                        column: *column,
                    })
                } else {
                    None
                }
            });
            ProjectedPath {
                query_hops,
                human_hops,
                terminal_hop,
                boundary,
            }
        })
        .collect();

    // Forward all diagnostics from the internal outcome (missing-witness-anchor,
    // path-limit-reached, state-limit-exceeded, etc. — already built by reconstruct_witness_paths).
    let diagnostics: Vec<WitnessDiagnosticPub> = outcome
        .diagnostics
        .into_iter()
        .map(|(kind, detail)| WitnessDiagnosticPub { kind, detail })
        .collect();

    WitnessOutcomePub {
        paths: projected,
        truncated: outcome.truncated,
        incomplete: outcome.incomplete,
        diagnostics,
    }
}

// ===========================================================================
// Native unit test — occurrence_id round-trips a hand-built canonical key.
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::snapshot::{SnapshotIdentityTable, SnapshotRange, SnapshotSourceAnchor};

    #[test]
    fn occurrence_id_round_trips_hand_built_key() {
        // Hand-built canonical key (direct-fact form: empty linkSignature).
        let routine_id = "g:Codeunit:50000#abc";
        let (key, link) =
            build_canonical_key(routine_id, &[], "operation", "r0/h/op1", "DB_MODIFY");
        assert_eq!(link, "");
        assert_eq!(key, "g:Codeunit:50000#abc||operation|r0/h/op1|DB_MODIFY");
        let occ = occurrence_id_from_key(&key, 0);
        // Round-trip: occ == sha256Hex(key)[..16].
        assert_eq!(occ, sha256_hex(&key)[..16].to_string());
        assert_eq!(occ.len(), 16);
        assert!(occ.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn link_signature_event_dispatch_hop_has_no_callsite() {
        // An event-dispatch hop with no callsiteId → segment `@/event-dispatch//`.
        let hop = QueryWitnessHop {
            kind: "event-dispatch",
            from_routine_id: "A".to_string(),
            from_display: "a".to_string(),
            to_routine_id: Some("B".to_string()),
            to_display: Some("b".to_string()),
            callee_display: None,
            callsite_id: None,
            event_id: Some("evt".to_string()),
            target_app_guid: None,
            edge_kind: Some("event-dispatch".to_string()),
            anchor: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        };
        let (_key, link) = build_canonical_key("R", &[vec![hop]], "callsite", "cs", "HTTP");
        assert_eq!(link, "A>B@/event-dispatch//");
    }

    /// #96: an implicit-trigger hop has no call site, so its firing op fills
    /// the site slot. Two trigger-first effects that differ only in the op
    /// must not share an occurrence key.
    #[test]
    fn link_signature_implicit_trigger_hop_is_keyed_by_its_op() {
        let hop = |op: &str| QueryWitnessHop {
            kind: "implicit-trigger",
            from_routine_id: "A".to_string(),
            from_display: "a".to_string(),
            to_routine_id: Some("T".to_string()),
            to_display: Some("t".to_string()),
            callee_display: None,
            callsite_id: None,
            event_id: None,
            target_app_guid: None,
            edge_kind: Some("implicit-trigger".to_string()),
            anchor: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: Some(op.to_string()),
        };
        let (k1, link) =
            build_canonical_key("R", &[vec![hop("op1")]], "operation", "w", "DB_INSERT");
        assert_eq!(link, "A>T@op1/implicit-trigger//");
        let (k2, _) = build_canonical_key("R", &[vec![hop("op2")]], "operation", "w", "DB_INSERT");
        assert_ne!(k1, k2);
    }

    // -----------------------------------------------------------------------
    // Helper: build a minimal Fact (SnapshotCapabilityFact) for unit tests.
    // -----------------------------------------------------------------------
    fn make_fact(
        op: &str,
        resource_kind: &str,
        resource_id: Option<&str>,
        provenance: &str,
        witness_operation_id: Option<&str>,
        witness_callsite_id: Option<&str>,
    ) -> Fact {
        crate::engine::l5::snapshot::SnapshotFactFields {
            subject: "root#sig".to_string(),
            op: op.to_string(),
            resource_kind: resource_kind.to_string(),
            resource_id: resource_id.map(|s| s.to_string()),
            resource_arg_source: None,
            confidence: "high".to_string(),
            provenance: provenance.to_string(),
            via: "direct".to_string(),
            witness_operation_id: witness_operation_id.map(|s| s.to_string()),
            witness_callsite_id: witness_callsite_id.map(|s| s.to_string()),
            extra: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            configured: false,
        }
        .into()
    }

    // -----------------------------------------------------------------------
    // Helper: build an empty CapabilitySnapshot (all vecs empty, no frames).
    // -----------------------------------------------------------------------
    fn empty_snapshot() -> CapabilitySnapshot {
        CapabilitySnapshot {
            identities: SnapshotIdentityTable {
                stable_ids: vec![],
                display_names: vec![],
            }
            .into(),
            capability_facts: vec![],
            typed_edges: Default::default(),
            operation_index: vec![],
            callsite_index: vec![],
            callsite_resolutions: Default::default(),
            analysis_gaps: Default::default(),
            coverage: vec![].into(),
            event_declarations: Default::default(),
            root_classifications: Default::default(),
            routine_order_frames: None,
            pd_solution: Default::default(),
            boundary: None,
            commit_scopes: Default::default(),
            extra_builtin_sites: Default::default(),
            unknown_code: Default::default(),
            flows: Default::default(),
            configured: Default::default(),
        }
    }

    // -----------------------------------------------------------------------
    // Oracle 1: multi-path TIE — two equal-length witness paths sort by
    // lexicographically-smaller `witness_hops_json` first (witness.ts:352-355).
    //
    // Level: serializer + sort-comparator (no BFS driver needed).
    // -----------------------------------------------------------------------
    #[test]
    fn multi_path_tie_sort_by_lex_smaller_json_first() {
        // Build two WitnessHop::Call paths with the SAME hop count (1 + 1 terminal = 2
        // hops each) but different routineIds so their JSON differs.
        // Path A: call to "routineA" + terminal op.
        let path_a = WitnessPath {
            hops: vec![
                WitnessHop::Call {
                    routine_id: "g:Codeunit:1#aaa".to_string(),
                    routine_display: "RouterA".to_string(),
                    callee_display: "DoA".to_string(),
                    callsite_id: "cs1".to_string(),
                    source_file: None,
                    line: None,
                    column: None,
                },
                WitnessHop::Terminal {
                    evidence_kind: TerminalKind::Synthetic,
                    operation_id: None,
                    callsite_id: None,
                    display_text: "insert table".to_string(),
                    source_file: None,
                    line: None,
                    column: None,
                },
            ]
            .into_iter()
            .map(Rc::new)
            .collect(),
            ..WitnessPath::default()
        };
        // Path B: call to "routineZ" + same terminal. "g:Codeunit:1#zzz" > "g:Codeunit:1#aaa"
        // so path_a JSON < path_b JSON.
        let path_b = WitnessPath {
            hops: vec![
                WitnessHop::Call {
                    routine_id: "g:Codeunit:1#zzz".to_string(),
                    routine_display: "RouterZ".to_string(),
                    callee_display: "DoZ".to_string(),
                    callsite_id: "cs1".to_string(),
                    source_file: None,
                    line: None,
                    column: None,
                },
                WitnessHop::Terminal {
                    evidence_kind: TerminalKind::Synthetic,
                    operation_id: None,
                    callsite_id: None,
                    display_text: "insert table".to_string(),
                    source_file: None,
                    line: None,
                    column: None,
                },
            ]
            .into_iter()
            .map(Rc::new)
            .collect(),
            ..WitnessPath::default()
        };

        // Confirm JSON serialization order matches expectation.
        let json_a = witness_hops_json(&path_a.hops);
        let json_b = witness_hops_json(&path_b.hops);
        assert!(
            json_a < json_b,
            "path_a JSON should be lex-smaller than path_b JSON: a={json_a:?} b={json_b:?}"
        );

        // Simulate the final sort (same as witness.ts:352-355 and the Rust BFS exit).
        // Intentionally reversed to verify the sort corrects the order.
        let mut paths: Vec<WitnessPath> = [path_b, path_a].into();
        paths.sort_by(|a, b| {
            if a.hops.len() != b.hops.len() {
                return a.hops.len().cmp(&b.hops.len());
            }
            witness_hops_json(&a.hops).cmp(&witness_hops_json(&b.hops))
        });

        // The lex-smaller path (path_a, routineA) must be first.
        assert!(
            matches!(&*paths[0].hops[0], WitnessHop::Call { routine_id, .. } if routine_id == "g:Codeunit:1#aaa"),
            "expected path_a (routineA) to sort first; got {:?}",
            paths[0].hops[0]
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 2: factEquivalent None-guard (witness.ts:380, asymmetric).
    //
    // Level: unit — fact_equivalent directly.
    // -----------------------------------------------------------------------
    #[test]
    fn fact_equivalent_none_guard_asymmetric() {
        // a.resource_id = Some("x"), b.resource_id = None → treated as equivalent
        // (the "either undefined → match" leniency).
        let a = make_fact(
            "insert",
            "table",
            Some("g/table/50000"),
            "direct",
            None,
            None,
        );
        let b = make_fact("insert", "table", None, "direct", None, None);
        assert!(
            fact_equivalent(&a, &b),
            "one-sided None resourceId should be treated as equivalent"
        );
        assert!(
            fact_equivalent(&b, &a),
            "symmetry: None ↔ Some should also be equivalent"
        );

        // Both Some and DIFFER → false.
        let c = make_fact(
            "insert",
            "table",
            Some("g/table/99999"),
            "direct",
            None,
            None,
        );
        assert!(
            !fact_equivalent(&a, &c),
            "both Some with different resourceIds should NOT be equivalent"
        );

        // Both Some and SAME → true.
        let d = make_fact(
            "insert",
            "table",
            Some("g/table/50000"),
            "direct",
            None,
            None,
        );
        assert!(
            fact_equivalent(&a, &d),
            "both Some with equal resourceIds should be equivalent"
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 3: object-run-unresolved edge → edge_to_hop returns None
    // (witness.ts:461-464 "BFS cannot walk through").
    //
    // Level: unit — edge_to_hop directly.
    // -----------------------------------------------------------------------
    #[test]
    fn object_run_unresolved_edge_to_hop_is_none() {
        let edge = SnapshotGraphEdge::ObjectRunUnresolved {
            kind: "object-run-unresolved",
            callsite_id: "cs_unresolved".to_string(),
            from: "root#sig".to_string(),
            target_object: None,
            target_id_source: SnapValueSource::Unknown,
            object_type: "Codeunit".to_string(),
            source_anchor: SnapshotSourceAnchor {
                source_unit_id: "su1".to_string(),
                range: SnapshotRange {
                    start_line: 1,
                    start_column: 0,
                    end_line: 1,
                    end_column: 10,
                },
                enclosing_routine_id: "root#sig".to_string(),
                syntax_kind: "method_call".to_string(),
            },
            edge_id: "eid-unresolved".to_string(),
        };
        let snap = empty_snapshot();
        let idx = build_fingerprint_indexes(&snap);
        assert!(
            edge_to_hop(&edge, &idx).is_none(),
            "object-run-unresolved should produce None from edge_to_hop"
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 4: occurrence dedup — two effects with the SAME canonicalKey get the
    // SAME factId (ordering-engine.ts seenCanonicalKeys); two with different keys
    // get different factIds.
    //
    // Level: unit — build_canonical_key + occurrence_id_from_key.
    // -----------------------------------------------------------------------
    #[test]
    fn occurrence_dedup_same_key_same_fact_id() {
        let routine = "g:Codeunit:50000#abc";

        // Two effects that produce the same canonical key (same routine, no via-paths,
        // same evidence kind/id, same effect type).
        let (key1, _) = build_canonical_key(routine, &[], "operation", "r0/op1", "DB_INSERT");
        let (key2, _) = build_canonical_key(routine, &[], "operation", "r0/op1", "DB_INSERT");
        assert_eq!(key1, key2);
        let id1 = occurrence_id_from_key(&key1, 0);
        let id2 = occurrence_id_from_key(&key2, 0);
        assert_eq!(id1, id2, "same canonical key must produce same factId");

        // Two effects with different effect types → different canonical keys → different factIds.
        let (key3, _) = build_canonical_key(routine, &[], "operation", "r0/op1", "DB_MODIFY");
        assert_ne!(key1, key3);
        let id3 = occurrence_id_from_key(&key3, 0);
        assert_ne!(
            id1, id3,
            "different canonical keys must produce different factIds"
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 5: seed-tie order-preservation — stable sort_by(.cmp) is a no-op on
    // equal keys, meaning insertion order is preserved for equal-routine seeds.
    // This grounds finding B (witness.ts:276 V8-stable-preserves-equal-key-order).
    //
    // Level: unit — sort_by on a Vec of equal-key items.
    // -----------------------------------------------------------------------
    #[test]
    fn seed_sort_equal_routine_preserves_insertion_order() {
        // Simulate the seed-sort scenario: multiple "State"-like items with the SAME
        // `routine` value. Stable sort must leave them in their original order.
        #[derive(Debug, PartialEq, Eq)]
        struct SeedItem {
            routine: String,
            insertion_index: usize,
        }

        let items: Vec<SeedItem> = vec![
            SeedItem {
                routine: "same#abc".to_string(),
                insertion_index: 0,
            },
            SeedItem {
                routine: "same#abc".to_string(),
                insertion_index: 1,
            },
            SeedItem {
                routine: "same#abc".to_string(),
                insertion_index: 2,
            },
        ];

        let mut sorted = items;
        sorted.sort_by(|a, b| a.routine.cmp(&b.routine));

        // All routines are equal → sort must not reorder (stable sort invariant).
        assert_eq!(sorted[0].insertion_index, 0);
        assert_eq!(sorted[1].insertion_index, 1);
        assert_eq!(sorted[2].insertion_index, 2);
    }

    // -----------------------------------------------------------------------
    // Oracle 6: synthetic-terminal direct fact (no witnessOperationId, no
    // witnessCallsiteId) → terminal_hop_from_fact emits Synthetic terminal
    // with display_text = "{op} {resourceKind}" and no IDs. The dedupe-key for
    // this terminal uses the "synthetic:op:resourceKind:resourceId" branch.
    //
    // Level: unit — terminal_hop_from_fact + dedupe_key (synthetic branch).
    // -----------------------------------------------------------------------
    #[test]
    fn synthetic_terminal_direct_fact_no_witness_anchor() {
        let fact = make_fact(
            "commit",
            "table",
            Some("g/table/50000"),
            "direct",
            None,
            None,
        );

        let snap = empty_snapshot();
        let idx = build_fingerprint_indexes(&snap);

        let hop = terminal_hop_from_fact(&fact, &idx);
        match &hop {
            WitnessHop::Terminal {
                evidence_kind,
                operation_id,
                callsite_id,
                display_text,
                ..
            } => {
                assert_eq!(*evidence_kind, TerminalKind::Synthetic);
                assert!(
                    operation_id.is_none(),
                    "synthetic terminal must have no operationId"
                );
                assert!(
                    callsite_id.is_none(),
                    "synthetic terminal must have no callsiteId"
                );
                assert_eq!(
                    display_text, "commit table",
                    "display_text must be '{{op}} {{resourceKind}}'"
                );
            }
            other => panic!("expected Terminal hop, got {other:?}"),
        }

        // The dedupe_key for a synthetic terminal must use the
        // "synthetic:op:resourceKind:resourceId" branch (no op/cs anchor).
        let detail: Vec<(String, String)> = vec![];
        let key = dedupe_key("COMMIT", Some(&hop), &fact, &detail);
        assert!(
            key.starts_with("COMMIT|synthetic:commit:table:g/table/50000|"),
            "dedupe_key synthetic branch must embed op/resourceKind/resourceId: {key:?}"
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 7 (#8): PER-PATH terminal conditionality. An effect reached via TWO
    // paths terminating at DIFFERENT controlContexts must compute each path's
    // conditionality from its OWN terminal hop — NOT from a single effect-level
    // (shortest-path) terminal applied to all paths. We build two raw WitnessPaths:
    //   - Path A: a top-level callsite hop, terminating at a top-level operation.
    //   - Path B: a conditional callsite hop, terminating at a loop-body operation.
    // Per-path: A → unconditional-on-success, B → loop-body (most-restrictive).
    // Effect fold (least-restrictive across paths) → unconditional-on-success.
    // If the engine used ONE terminal for both paths, B would not be loop-body.
    // -----------------------------------------------------------------------
    #[test]
    fn per_path_terminal_conditionality_differs_per_path() {
        use crate::engine::l5::conditionality::{CONDITIONAL, LOOP_BODY, UNCONDITIONAL};

        // Terminal-context maps: op "opTop" is top-level; op "opLoop" is loop-body.
        let mut op_ctx: HashMap<&str, Option<&str>> = HashMap::new();
        op_ctx.insert("opTop", Some("top-level"));
        op_ctx.insert("opLoop", Some("loop-body"));
        // Callsite ctx: cs "csTop" top-level, cs "csCond" conditional.
        let mut cs_ctx: HashMap<&str, Option<&str>> = HashMap::new();
        cs_ctx.insert("csTop", Some("top-level"));
        cs_ctx.insert("csCond", Some("conditional"));

        let path_a = WitnessPath {
            hops: vec![
                WitnessHop::Call {
                    routine_id: "r#callee".into(),
                    routine_display: "Callee".into(),
                    callee_display: "Do".into(),
                    callsite_id: "csTop".into(),
                    source_file: None,
                    line: None,
                    column: None,
                },
                WitnessHop::Terminal {
                    evidence_kind: TerminalKind::Operation,
                    operation_id: Some("opTop".into()),
                    callsite_id: None,
                    display_text: String::new(),
                    source_file: None,
                    line: None,
                    column: None,
                },
            ]
            .into_iter()
            .map(Rc::new)
            .collect(),
            ..WitnessPath::default()
        };
        let path_b = WitnessPath {
            hops: vec![
                WitnessHop::Call {
                    routine_id: "r#callee".into(),
                    routine_display: "Callee".into(),
                    callee_display: "Do".into(),
                    callsite_id: "csCond".into(),
                    source_file: None,
                    line: None,
                    column: None,
                },
                WitnessHop::Terminal {
                    evidence_kind: TerminalKind::Operation,
                    operation_id: Some("opLoop".into()),
                    callsite_id: None,
                    display_text: String::new(),
                    source_file: None,
                    line: None,
                    column: None,
                },
            ]
            .into_iter()
            .map(Rc::new)
            .collect(),
            ..WitnessPath::default()
        };

        let ca = compute_path_conditionality(&path_a, &cs_ctx, &op_ctx);
        let cb = compute_path_conditionality(&path_b, &cs_ctx, &op_ctx);
        // Path A: hops [top-level] + terminal top-level → most-restrictive = unconditional.
        assert_eq!(ca, UNCONDITIONAL);
        // Path B: hops [conditional] + terminal loop-body → most-restrictive = loop-body.
        assert_eq!(cb, LOOP_BODY);
        assert_ne!(
            ca, cb,
            "the two paths MUST yield different conditionalities (#8 per-path terminal)"
        );

        // Effect fold: least-restrictive across the two paths → unconditional.
        let folded = crate::engine::l5::conditionality::effect_conditionality(&[ca, cb], false);
        assert_eq!(folded, UNCONDITIONAL);

        // Control: if (buggily) BOTH paths used path B's loop-body terminal, path A would
        // become loop-body and the fold would be loop-body — NOT unconditional. Assert the
        // buggy outcome differs, proving the per-path threading matters.
        let buggy_a =
            crate::engine::l5::conditionality::path_conditionality(&[CONDITIONAL], LOOP_BODY); // A's hop + B's terminal
        assert_eq!(buggy_a, LOOP_BODY);
        let buggy_fold =
            crate::engine::l5::conditionality::effect_conditionality(&[buggy_a, cb], false);
        assert_ne!(
            buggy_fold, folded,
            "shared-terminal (buggy) fold must differ from per-path fold"
        );
    }

    // -----------------------------------------------------------------------
    // Review-finding regression: an identity-duplicate's FIRST occurrence must
    // merge-normalize the accumulator (via `merge_normalize_via_paths`) instead of
    // leaving a fresh-insert entry's RAW BFS order un-normalized.
    //
    // `merge_normalize_via_paths` is the pure, extracted helper both the live MERGE
    // branch and the identity-duplicate path in `digest_one_root` call — testing it
    // directly exercises the EXACT code both paths run (a full `digest_one_root`
    // fixture would need a whole `CapabilitySnapshot`/`FingerprintIndexes` graph to
    // reach this code and would only re-verify plumbing already covered by the CDO
    // byte-compare; the divergence itself lives entirely in this helper).
    // -----------------------------------------------------------------------

    /// ENG-105: a `HopCache`'s dense memo slots belong to ONE edge slice. Asked
    /// about edge 0 of a second, equally long slice, it must not hand back the
    /// first slice's edge-0 memo (an address key never collided; an index does).
    /// Hand-stated: two indexes whose edge 0 leaves different routines.
    ///
    /// DISCRIMINATION (2026-11-16): `DenseMemos::index_of` without its slice check
    /// -> the second edge reads the first one's hop (call site "cs-A1", not "cs-B1").
    #[test]
    fn hop_cache_reused_slot_table_starts_empty() {
        // ENG-106: a dropped cache hands its slot table to the next cache on the
        // thread. Hand-stated: two equally long slices whose edge 0 differs; the
        // second cache, on the first one's table, must build its own memo.
        // DISCRIMINATION (2026-11-16): `DenseMemos::drop` not emptying the
        // filled slots -> the second cache reads "cs-A1" (red). Restored: green.
        let snapshot_with = |from: &str| {
            let mut snap = empty_snapshot();
            *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
                call_edge(from, "X", &format!("cs-{from}")),
                call_edge("X", "Y", "cs-xy"),
            ];
            snap
        };
        let (sa, sb) = (snapshot_with("A1"), snapshot_with("B1"));
        let (ia, ib) = (
            build_fingerprint_indexes(&sa),
            build_fingerprint_indexes(&sb),
        );
        let site_of = |m: &NodeMemo| match &*m.hop {
            WitnessHop::Call { callsite_id, .. } => callsite_id.clone(),
            other => panic!("a call hop: {other:?}"),
        };
        let first = {
            let mut hc = HopCache::default();
            site_of(&hc.get(&ia.typed_edges[0], &ia))
        };
        assert_eq!(first, "cs-A1");
        let spare = SPARE_SLOTS.with(|s| s.borrow().len());
        assert!(
            spare >= 2,
            "precondition: the first table went back ({spare})"
        );
        let mut hc = HopCache::default();
        assert_eq!(site_of(&hc.get(&ib.typed_edges[0], &ib)), "cs-B1");
    }

    #[test]
    fn hop_cache_slots_belong_to_one_edge_slice() {
        let snapshot_with = |from: &str| {
            let mut snap = empty_snapshot();
            *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
                call_edge(from, "X", &format!("cs-{from}")),
                call_edge("X", "Y", "cs-xy"),
            ];
            snap
        };
        let (sa, sb) = (snapshot_with("A1"), snapshot_with("B1"));
        let (ia, ib) = (
            build_fingerprint_indexes(&sa),
            build_fingerprint_indexes(&sb),
        );
        assert_eq!(ia.typed_edges.len(), ib.typed_edges.len(), "precondition");
        let mut hc = HopCache::default();
        let site_of = |m: &NodeMemo| match &*m.hop {
            WitnessHop::Call { callsite_id, .. } => callsite_id.clone(),
            other => panic!("a call hop: {other:?}"),
        };
        let a = hc.get(&ia.typed_edges[0], &ia);
        let b = hc.get(&ib.typed_edges[0], &ib);
        assert_eq!(site_of(&a), "cs-A1");
        assert_eq!(site_of(&b), "cs-B1", "the second slice's own edge");
    }

    /// Minimal QueryWitnessHop for path-length/sort tests. Only `from_routine_id`
    /// varies, so the hop JSON (which `merge_normalize_via_paths` sorts and
    /// dedupes by) orders exactly as the tags do.
    fn mk_hop(tag: &str) -> QueryWitnessHop {
        QueryWitnessHop {
            kind: "call",
            from_routine_id: format!("R{tag}"),
            from_display: tag.to_string(),
            to_routine_id: None,
            to_display: None,
            callee_display: None,
            callsite_id: None,
            event_id: None,
            target_app_guid: None,
            edge_kind: None,
            anchor: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            operation_id: None,
        }
    }

    #[test]
    fn first_duplicate_normalization_matches_reference_two_full_merges() {
        // Reproduce the review finding's divergence scheme: a fresh-insert entry
        // stores paths in RAW BFS final order — NOT sorted by (projected_len, json).
        // Here: a raw-len-2 ("terminal") path stored BEFORE a raw-len-1 ("boundary")
        // path, i.e. the OPPOSITE of merge-normalized order (which sorts shortest
        // first, then lexicographically by json).
        let terminal_path = vec![mk_hop("t1"), mk_hop("t2")]; // len 2
        let boundary_path = vec![mk_hop("b1")]; // len 1
        let raw_paths = vec![
            ProjPath::from_hops(terminal_path.clone()),
            ProjPath::from_hops(boundary_path.clone()),
        ];
        let raw_conds: Vec<crate::engine::l5::conditionality::EffectConditionality> =
            vec![crate::engine::l5::conditionality::UNCONDITIONAL; 2];
        let raw_jsons = vec![
            query_hops_json(&terminal_path),
            query_hops_json(&boundary_path),
        ];
        let jsons_of = |ps: &[ProjPath]| -> Vec<String> {
            ps.iter()
                .map(|p| query_hops_json(&p.materialize()))
                .collect()
        };

        // This IS the fresh-insert branch's stored state (`all_paths`/`had_truncation`
        // set directly from `outcome`/`projected_paths` — never sorted). Simulate it
        // directly rather than via a helper, since the fresh-insert branch never
        // normalizes.
        let existing_had_truncation = false;

        // --- Our fix: FIRST duplicate normalizes with an EMPTY new contribution. ---
        let (via_dup, trunc_dup, all_paths_dup, conds_dup) = merge_normalize_via_paths(
            &raw_paths,
            &raw_conds,
            existing_had_truncation,
            &[],
            &[],
            false,
            3,
        );
        let jsons_dup = jsons_of(&all_paths_dup);

        // --- Reference: OLD code's real MERGE branch, fed the duplicate's OWN
        // contribution as a genuine "new" fact (byte-identical to the existing
        // paths, since identical BFS inputs ⇒ identical outcome — see
        // `effect_fact_loop_identity`'s doc). This is what actually running BFS a
        // second time for the duplicate and merging it for real would have produced.
        let (via_ref, trunc_ref, all_paths_ref, conds_ref) = merge_normalize_via_paths(
            &raw_paths,
            &raw_conds,
            existing_had_truncation,
            &raw_paths,
            &raw_conds,
            false,
            3,
        );
        let jsons_ref = jsons_of(&all_paths_ref);

        assert_eq!(
            jsons_dup, jsons_ref,
            "first-duplicate normalization (no new paths) must match a real second full merge"
        );
        assert_eq!(conds_dup, conds_ref);
        assert_eq!(trunc_dup, trunc_ref);
        assert_eq!(via_dup.len(), via_ref.len());
        for (a, b) in via_dup.iter().zip(via_ref.iter()) {
            assert_eq!(a.len(), b.len());
        }
        assert_eq!(all_paths_dup.len(), all_paths_ref.len());

        // And prove the fix actually CHANGES the un-normalized fresh-insert state:
        // sorted-first-by-len puts the boundary (len 1) path ahead of the terminal
        // (len 2) path — the reverse of the raw insertion order above.
        assert_eq!(
            jsons_dup,
            vec![raw_jsons[1].clone(), raw_jsons[0].clone()],
            "normalization must re-sort the raw fresh-insert order by (len, json)"
        );
        assert_ne!(
            jsons_dup, raw_jsons,
            "the raw fresh-insert order must actually be non-normalized for this test \
             to be meaningful"
        );
    }

    #[test]
    fn second_and_later_duplicates_are_a_no_op_fixed_point() {
        // An already merge-normalized (sorted + deduped) list must be unchanged by
        // a further identity-duplicate normalization pass (SECOND+ duplicates are
        // skipped outright in `digest_one_root`, but this proves WHY that is sound:
        // normalizing an already-normalized list with no new paths is a fixed point).
        let sorted_raw = vec![vec![mk_hop("b1")], vec![mk_hop("t1"), mk_hop("t2")]];
        let sorted_jsons: Vec<String> = sorted_raw.iter().map(|p| query_hops_json(p)).collect();
        let sorted_paths: Vec<ProjPath> = sorted_raw.into_iter().map(ProjPath::from_hops).collect();
        let sorted_conds: Vec<crate::engine::l5::conditionality::EffectConditionality> =
            vec![crate::engine::l5::conditionality::UNCONDITIONAL; 2];

        let (via, had_truncation, all_paths, conds) =
            merge_normalize_via_paths(&sorted_paths, &sorted_conds, false, &[], &[], false, 3);
        let jsons: Vec<String> = all_paths
            .iter()
            .map(|p| query_hops_json(&p.materialize()))
            .collect();

        assert_eq!(
            jsons, sorted_jsons,
            "already-normalized order must be unchanged"
        );
        assert_eq!(conds, sorted_conds);
        assert!(!had_truncation);
        assert_eq!(all_paths.len(), 2);
        assert_eq!(via.len(), 2);
    }

    /// `SnapTempState` has no `PartialEq` (production code has no need for it) — a
    /// small structural comparator local to this test avoids adding a derive to
    /// `snapshot.rs` for test-only purposes.
    fn temp_state_eq(a: &Option<SnapTempState>, b: &Option<SnapTempState>) -> bool {
        match (a, b) {
            (None, None) => true,
            (
                Some(SnapTempState::Known { value: v1 }),
                Some(SnapTempState::Known { value: v2 }),
            ) => v1 == v2,
            (
                Some(SnapTempState::ParameterDependent {
                    parameter_index: p1,
                }),
                Some(SnapTempState::ParameterDependent {
                    parameter_index: p2,
                }),
            ) => p1 == p2,
            (Some(SnapTempState::Unknown), Some(SnapTempState::Unknown)) => true,
            _ => false,
        }
    }

    #[test]
    fn merge_temp_state_recomputes_for_real_not_assumed_idempotent() {
        // existing known-temp=true, new NOT known-temp → downgrades to `new`
        // (mirrors the live MERGE branch's formula exactly).
        let known_true = Some(SnapTempState::Known { value: true });
        let known_false = Some(SnapTempState::Known { value: false });

        let downgraded = merge_temp_state(&known_true, &known_false);
        assert!(
            temp_state_eq(&downgraded, &known_false),
            "existing known-temp merged with a non-known-temp new value must downgrade"
        );

        // Re-applying the SAME `new` value again must be a no-op (idempotent for a
        // repeated identical duplicate) — this is the case
        // `digest_one_root`'s SECOND+ duplicate skip relies on.
        let reapplied = merge_temp_state(&downgraded, &known_false);
        assert!(
            temp_state_eq(&reapplied, &downgraded),
            "re-applying the identical new value must not change the result further"
        );

        // Both known-temp=true → stays existing (unchanged, no downgrade).
        let both_true = merge_temp_state(&known_true, &known_true);
        assert!(temp_state_eq(&both_true, &known_true));

        // A stored record wins over a caller's one, whichever came first (ENG-1026; break b49).
        let by_caller = Some(SnapTempState::ParameterDependent { parameter_index: 0 });
        for (a, b) in [(&by_caller, &known_false), (&known_false, &by_caller)] {
            assert!(temp_state_eq(&merge_temp_state(a, b), &known_false));
        }
    }

    /// `merge_normalize_via_paths` keeps the old semantics: stable sort by
    /// `(len, query_hops_json)`, then first-wins dedupe by that JSON. The
    /// duplicates here are built from SEPARATE hop objects (no shared `Rc`) and are
    /// NOT adjacent in the input, so only the sort can bring them together; each
    /// carries a different conditionality, so the survivor is visible.
    #[test]
    fn merge_normalize_matches_the_json_reference_on_non_adjacent_duplicates() {
        use crate::engine::l5::conditionality::{CONDITIONAL, LOOP_BODY, UNCONDITIONAL};
        let raw: Vec<Vec<QueryWitnessHop>> = vec![
            vec![mk_hop("c"), mk_hop("a")],
            vec![mk_hop("b")],
            vec![mk_hop("a"), mk_hop("z")],
        ];
        let new_raw: Vec<Vec<QueryWitnessHop>> = vec![
            vec![mk_hop("b")], // dup of raw[1] (after it in input order)
            vec![mk_hop("a"), mk_hop("a")],
            vec![mk_hop("c"), mk_hop("a")], // dup of raw[0]
        ];
        let conds = vec![UNCONDITIONAL, CONDITIONAL, LOOP_BODY];
        let new_conds = vec![LOOP_BODY, UNCONDITIONAL, CONDITIONAL];

        // Reference: the pre-`ProjPath` algorithm, on JSON strings.
        let mut reference: Vec<(String, usize, _)> = raw
            .iter()
            .zip(&conds)
            .chain(new_raw.iter().zip(&new_conds))
            .map(|(p, c)| (query_hops_json(p), p.len(), *c))
            .collect();
        reference.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let mut seen = std::collections::HashSet::new();
        reference.retain(|(j, _, _)| seen.insert(j.clone()));

        let paths: Vec<ProjPath> = raw.into_iter().map(ProjPath::from_hops).collect();
        let new_paths: Vec<ProjPath> = new_raw.into_iter().map(ProjPath::from_hops).collect();
        let (via, trunc, all, all_conds) =
            merge_normalize_via_paths(&paths, &conds, false, &new_paths, &new_conds, false, 3);

        let got: Vec<(String, _)> = all
            .iter()
            .map(|p| query_hops_json(&p.materialize()))
            .zip(all_conds.iter().copied())
            .collect();
        let want: Vec<(String, _)> = reference.iter().map(|(j, _, c)| (j.clone(), *c)).collect();
        assert_eq!(got.len(), 4, "two of the six paths are duplicates");
        assert_eq!(got, want);
        assert!(trunc, "4 unique paths > max 3");
        assert_eq!(via.len(), 3);
        for (v, (j, _)) in via.iter().zip(&want) {
            assert_eq!(&query_hops_json(v), j);
        }
    }

    /// What [`check_witness_bfs`] saw: BFS calls, paths, equal-length path pairs
    /// with different JSON, and path pairs that reach the same routine through
    /// two different edges at the same depth (the shape a `HopCache` keyed by
    /// anything coarser than the edge would merge).
    #[derive(Default, Debug)]
    struct BfsStats {
        calls: usize,
        paths: usize,
        same_len_pairs: usize,
        same_routine_other_edge: usize,
    }

    /// The checks of the two tests below, for every inherited fact of every root.
    fn check_witness_bfs(resolved: &Model, label: &str, stats: &mut BfsStats) {
        let outcome_key = |o: &WitnessOutcomeExt| {
            (
                o.paths
                    .iter()
                    .map(|p| witness_hops_json(&p.hops))
                    .collect::<Vec<_>>(),
                o.projected.as_ref().map(|ps| {
                    ps.iter()
                        .map(|p| query_hops_json(&p.materialize()))
                        .collect::<Vec<_>>()
                }),
                o.truncated,
                o.incomplete,
                o.diagnostics.clone(),
            )
        };
        let snap = compose_snapshot(resolved);
        let idx = build_fingerprint_indexes(&snap);
        let shared_carriers = CarrierCache::default();
        let mut roots: Vec<&String> = idx.routine_display_by_id.keys().collect();
        roots.sort();
        for rid in roots {
            let display = &idx.routine_display_by_id[rid];
            let (mut root_hops, mut root_dags) = (HopCache::default(), DagCache::default());
            let facts = idx
                .facts_by_routine
                .get(rid.as_str())
                .cloned()
                .unwrap_or_default();
            for fact in facts.iter().filter(|f| f.provenance() != "direct") {
                // The uncapped run's (paths, truncated, incomplete), for the
                // cap-2 run's prefix oracle (#97).
                let mut uncapped: Option<(Vec<String>, bool, bool)> = None;
                for cap in [HARD_PATH_CAP, 2] {
                    let shared = reconstruct_witness_paths(
                        rid,
                        fact,
                        &idx,
                        cap,
                        &mut root_hops,
                        &mut root_dags,
                        &shared_carriers,
                    );
                    let fresh = reconstruct_witness_paths(
                        rid,
                        fact,
                        &idx,
                        cap,
                        &mut HopCache::default(),
                        &mut DagCache::default(),
                        &CarrierCache::default(),
                    );
                    let where_ = format!("{label} root {rid} cap {cap}");
                    assert!(outcome_key(&shared) == outcome_key(&fresh), "{where_}");
                    stats.calls += 1;
                    let jsons: Vec<String> = shared
                        .paths
                        .iter()
                        .map(|p| witness_hops_json(&p.hops))
                        .collect();
                    // #97: when neither run is `incomplete`, the capped witness
                    // is the prefix of the uncapped one in reported order, and
                    // a cap that lost a path is flagged. The proofs' flag is
                    // conservative, so the converse is not asserted.
                    match &uncapped {
                        None => {
                            uncapped = Some((jsons.clone(), shared.truncated, shared.incomplete))
                        }
                        Some((all, all_truncated, all_incomplete))
                            if !all_incomplete && !shared.incomplete =>
                        {
                            assert_eq!(
                                jsons,
                                all[..all.len().min(cap)],
                                "{where_}: not the uncapped prefix"
                            );
                            if all.len() > cap || *all_truncated {
                                assert!(shared.truncated, "{where_}: a lost path is not flagged");
                            }
                        }
                        Some(_) => {}
                    }
                    // One path per key, in key order (spec §14.3.1 item 4).
                    if shared.projected.is_some() {
                        let keys = w4b_keys(&shared);
                        assert!(
                            keys.windows(2).all(|k| k[0] < k[1]),
                            "{where_}: paths out of key order: {keys:?}"
                        );
                    }
                    for (i, w) in shared.paths.windows(2).enumerate() {
                        let (a, b) = (&w[0].hops, &w[1].hops);
                        if a.len() == b.len() && jsons[i] != jsons[i + 1] {
                            stats.same_len_pairs += 1;
                        }
                        let same_routine_other_edge = a.iter().zip(b.iter()).any(|(x, y)| {
                            x.routine_id().is_some()
                                && x.routine_id() == y.routine_id()
                                && witness_hop_json(x) != witness_hop_json(y)
                        });
                        if same_routine_other_edge {
                            stats.same_routine_other_edge += 1;
                        }
                    }
                    // `None` only on the early first-hop-not-found returns.
                    let Some(projected) = shared.projected.as_ref() else {
                        assert!(shared.paths.is_empty(), "{where_}");
                        continue;
                    };
                    assert_eq!(projected.len(), shared.paths.len(), "{where_}");
                    for (p, q) in shared.paths.iter().zip(projected) {
                        assert_eq!(
                            query_hops_json(&q.materialize()),
                            query_hops_json(&project_path(p, rid, display, &idx)),
                            "{where_}"
                        );
                    }
                    stats.paths += shared.paths.len();
                }
            }
        }
    }

    /// The witness over every `tests/r0-corpus` fixture, checked against
    /// reference re-derivations of what it used to compute directly:
    /// - one path per key, in key order (projected length, projected JSON, end
    ///   key);
    /// - `projected[i]` is exactly `project_path(&paths[i])`;
    /// - sharing one `HopCache` and `DagCache` across a root's calls and one
    ///   `CarrierCache` across all roots gives the same outcome as fresh caches
    ///   per call.
    #[test]
    fn witness_bfs_matches_reference_on_r0_corpus() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let mut dirs: Vec<_> = std::fs::read_dir(&corpus)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.join("app.json").is_file())
            .collect();
        dirs.sort();
        let mut stats = BfsStats::default();
        for dir in &dirs {
            if let Some(resolved) =
                crate::program::model::program_calls::assemble_and_resolve_workspace_program(
                    &crate::program::inputs::WorkspaceInputs::read(dir, &Default::default()),
                    false,
                    crate::program::model::workspace::AssemblyNeeds::BASE,
                )
            {
                check_witness_bfs(&resolved, &dir.display().to_string(), &mut stats);
            }
        }
        // The checks above are vacuous without BFS calls, paths and equal-length
        // pairs that the tiebreak has to order.
        assert!(stats.calls > 100, "{stats:?}");
        assert!(stats.paths > 100, "{stats:?}");
        assert!(stats.same_len_pairs > 0, "{stats:?}");
    }

    /// The same checks on a hand-made diamond the corpus lacks: `Mid` calls
    /// `Leaf` twice, so `Root`'s witness has two equal-length paths that reach
    /// `Leaf` through two different edges. A hop cache keyed by the target
    /// routine (not the edge) would give both paths the first edge's hop.
    #[test]
    fn witness_bfs_matches_reference_on_a_two_edge_diamond() {
        let src = r#"table 50100 "T7b Tab"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
}

codeunit 50100 "T7b Diamond"
{
    procedure Root()
    begin
        Mid();
    end;

    procedure Mid()
    begin
        Leaf();
        Leaf();
    end;

    procedure Leaf()
    var
        Rec: Record "T7b Tab";
    begin
        Rec.Insert();
    end;
}
"#;
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &[("Diamond.al".to_string(), src.to_string())],
                "00000000-0000-0000-0000-00000000d1a0",
            );
        let mut stats = BfsStats::default();
        check_witness_bfs(&resolved, "diamond", &mut stats);
        // The stated precondition: the diamond's two Leaf edges are walked.
        assert!(stats.same_routine_other_edge > 0, "{stats:?}");
        assert!(stats.same_len_pairs > 0, "{stats:?}");
    }

    /// `CarrierCache` must keep the temp classes apart: a temporary and a
    /// physical insert into the same table have different carriers. Each sits
    /// two calls below its root. Whichever root runs first fills the shared
    /// cache; a key without the temp class would hand the other root's fact
    /// that set, and its writer would never be reached.
    #[test]
    fn witness_carrier_cache_separates_temp_classes() {
        let src = r#"table 50101 "T7b Tab2"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
}

codeunit 50101 "T7b Temp Classes"
{
    procedure RootA()
    begin
        MidA();
    end;

    procedure MidA()
    begin
        TempW();
    end;

    procedure TempW()
    var
        Rec: Record "T7b Tab2" temporary;
    begin
        Rec.Insert();
    end;

    procedure RootB()
    begin
        MidB();
    end;

    procedure MidB()
    begin
        PhysW();
    end;

    procedure PhysW()
    var
        Rec: Record "T7b Tab2";
    begin
        Rec.Insert();
    end;
}
"#;
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &[("TempClasses.al".to_string(), src.to_string())],
                "00000000-0000-0000-0000-00000000d1a1",
            );
        // The stated precondition: one known-temp and one physical inherited
        // insert whose keys differ ONLY in the temp class.
        let snap = compose_snapshot(&resolved);
        let inherited: Vec<&Fact> = snap
            .capability_facts
            .iter()
            .filter(|f| f.provenance() != "direct" && f.op() == "insert")
            .collect();
        let rest = |f: &Fact| CarrierKey {
            known_temp: false,
            ..CarrierKey::of(f)
        };
        let pair = inherited.iter().enumerate().any(|(i, a)| {
            inherited[i + 1..]
                .iter()
                .any(|b| is_known_temp_snap(a) != is_known_temp_snap(b) && rest(a) == rest(b))
        });
        assert!(
            pair,
            "no temp/physical inherited insert pair: {}",
            inherited.len()
        );
        let mut stats = BfsStats::default();
        check_witness_bfs(&resolved, "temp-classes", &mut stats);
        assert!(stats.paths > 0, "{stats:?}");
    }

    // -----------------------------------------------------------------------
    // #69 D3 — depth-0 proofs over a hand-built arena.
    // -----------------------------------------------------------------------

    fn call_edge(from: &str, to: &str, cs: &str) -> SnapshotGraphEdge {
        SnapshotGraphEdge::DirectCall {
            kind: "direct-call",
            callsite_id: cs.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            source_anchor: SnapshotSourceAnchor {
                source_unit_id: "su".to_string(),
                range: SnapshotRange {
                    start_line: 1,
                    start_column: 0,
                    end_line: 1,
                    end_column: 1,
                },
                enclosing_routine_id: from.to_string(),
                syntax_kind: "call".to_string(),
            },
            edge_id: format!("e-{cs}"),
        }
    }

    fn anchor(routine: &str) -> SnapshotSourceAnchor {
        SnapshotSourceAnchor {
            source_unit_id: "su".to_string(),
            range: SnapshotRange {
                start_line: 1,
                start_column: 0,
                end_line: 1,
                end_column: 1,
            },
            enclosing_routine_id: routine.to_string(),
            syntax_kind: "x".to_string(),
        }
    }

    fn event_edge(from: &str, to: &str, ev: &str) -> SnapshotGraphEdge {
        SnapshotGraphEdge::EventDispatch {
            kind: "event-dispatch",
            from: from.to_string(),
            to: to.to_string(),
            event_id: ev.to_string(),
            publish_anchor: anchor(from),
            subscriber_anchor: anchor(to),
            edge_id: format!("e-{ev}-{to}"),
        }
    }

    fn trigger_edge(from: &str, to: &str, op: &str) -> SnapshotGraphEdge {
        SnapshotGraphEdge::ImplicitTrigger {
            kind: "implicit-trigger",
            from: from.to_string(),
            to: to.to_string(),
            operation_id: op.to_string(),
            trigger_kind: "OnInsert".to_string(),
            fires: crate::engine::l4::combined_graph::TriggerFires::Always,
            anchor: None,
            edge_id: format!("e-{op}"),
        }
    }

    /// #98 A1b: `fact_first_hop` precedence, and `is_first_hop`'s Event arm
    /// matches exactly the event-dispatch edge with the same event id. Call-site
    /// and op facts never match an event edge.
    #[test]
    fn is_first_hop_matches_an_event_fact_to_its_event_edge_only() {
        let ev = "app/Codeunit/1/event/onx";
        let mut ev_fact =
            make_fact("insert", "table", Some("T"), "inherited", Some("op0"), None).fields();
        ev_fact.witness_first_hop_event_id = Some(ev.to_string());
        let ev_fact: Fact = ev_fact.into();
        assert_eq!(fact_first_hop(&ev_fact), Some(FirstHop::Event(ev)));

        let same = event_edge("P", "S1", ev);
        let same_other_sub = event_edge("P", "S2", ev);
        let other = event_edge("P", "S1", "app/Codeunit/1/event/ony");
        let call = call_edge("P", "S1", "cs1");
        let trig = trigger_edge("P", "S1", "op9");
        assert!(is_first_hop(&same, &ev_fact));
        assert!(is_first_hop(&same_other_sub, &ev_fact), "id alone, no `to`");
        assert!(!is_first_hop(&other, &ev_fact));
        assert!(!is_first_hop(&call, &ev_fact));
        assert!(!is_first_hop(&trig, &ev_fact));

        let cs_fact = make_fact("insert", "table", Some("T"), "inherited", None, Some("cs1"));
        assert_eq!(fact_first_hop(&cs_fact), Some(FirstHop::Callsite("cs1")));
        assert!(is_first_hop(&call, &cs_fact));
        assert!(!is_first_hop(&same, &cs_fact));

        let mut op_fact = make_fact("insert", "table", Some("T"), "inherited", None, None).fields();
        op_fact.witness_first_hop_operation_id = Some("op9".to_string());
        let op_fact: Fact = op_fact.into();
        assert_eq!(fact_first_hop(&op_fact), Some(FirstHop::Op("op9")));
        assert!(is_first_hop(&trig, &op_fact));
        assert!(!is_first_hop(&same, &op_fact));

        let direct = make_fact("insert", "table", Some("T"), "direct", Some("op0"), None);
        assert_eq!(fact_first_hop(&direct), None);
        assert!(!is_first_hop(&same, &direct));
    }

    /// An insert fact into table T, with a temp state.
    fn insert_fact(
        subject: &str,
        provenance: &str,
        op: Option<&str>,
        cs: Option<&str>,
        temp: SnapTempState,
    ) -> Fact {
        let mut f = make_fact("insert", "table", Some("T"), provenance, op, cs).fields();
        f.subject = subject.to_string();
        f.extra = Some(SnapCapabilityExtra::Table {
            op_subtype: None,
            record_variable_id: None,
            temp_state: Some(temp),
        });
        f.into()
    }

    fn state(
        routine: &str,
        temp_state: TempStateKind,
        seed: bool,
        links: std::ops::Range<usize>,
    ) -> crate::engine::l5::snapshot::StateNode {
        crate::engine::l5::snapshot::StateNode {
            producer_fact: 0,
            temp_state,
            routine: routine.into(),
            seed,
            links,
        }
    }

    /// The owner's seed is never a proof carrier for the owner's own fact
    /// (that fact is direct and takes Case A).
    #[test]
    fn seed_state_is_not_a_proof_carrier() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![insert_fact(
            "R",
            "direct",
            Some("op0"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        snap.pd_solution.states =
            vec![state("R", TempStateKind::ParameterDependent(0), true, 0..0)];
        snap.pd_solution.by_routine.insert("R".into(), vec![0]);
        let f = insert_fact(
            "R",
            "inherited",
            None,
            Some("cs"),
            SnapTempState::ParameterDependent { parameter_index: 0 },
        );
        let idx = build_fingerprint_indexes(&snap);
        let out = enumerate_proofs("R", &f, &idx, HARD_PATH_CAP, &mut HopCache::default());
        assert!(out.paths.is_empty(), "{:?}", out.paths);
    }

    /// The BFS carrier predicate (#69 D3) refuses a raw producer: a direct fact
    /// whose own temp state is parameter-dependent never terminates the BFS for
    /// an inherited fact of the same op and (non-temporary) class — it is a
    /// proof's business. An ordinary known(false) direct fact still does.
    #[test]
    fn bfs_carrier_refuses_a_raw_producer() {
        let pd = insert_fact(
            "R",
            "direct",
            Some("op0"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        );
        let ordinary = insert_fact(
            "R",
            "direct",
            Some("op1"),
            None,
            SnapTempState::Known { value: false },
        );
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs"),
            SnapTempState::Known { value: false },
        );
        assert!(!is_bfs_carrier(&pd, &f));
        assert!(is_bfs_carrier(&ordinary, &f));
    }

    /// A proof may revisit a routine but never a state: `Perm`'s two states
    /// (PD0 ↔ PD1, a parameter swap) form a cycle above the seed in `Helper`.
    /// The one proof enters `Perm` twice; going round the cycle is not a proof.
    #[test]
    fn proof_never_revisits_a_state() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![insert_fact(
            "Helper",
            "direct",
            Some("op0"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        // 0: Root → Perm, 1: Perm → Perm (the swap), 2: Perm → Helper.
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "Perm", "cs-root"),
            call_edge("Perm", "Perm", "cs-self"),
            call_edge("Perm", "Helper", "cs-help"),
        ];
        let arena = &mut snap.pd_solution;
        arena.states = vec![
            state("Helper", TempStateKind::ParameterDependent(0), true, 0..0),
            // (Perm, PD0): Helper's seed, and (Perm, PD1) across the swap.
            state("Perm", TempStateKind::ParameterDependent(0), false, 0..2),
            // (Perm, PD1): (Perm, PD0) across the swap.
            state("Perm", TempStateKind::ParameterDependent(1), false, 2..3),
            // (Root, known(false)): Root passes a real record as Perm's B.
            state("Root", TempStateKind::Known(false), false, 3..4),
        ];
        arena.links = vec![(0, 2), (2, 1), (1, 1), (2, 0)];
        arena.by_routine.insert("Helper".into(), vec![0]);
        arena.by_routine.insert("Perm".into(), vec![1, 2]);
        arena.by_routine.insert("Root".into(), vec![3]);
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let out = enumerate_proofs("Root", &f, &idx, HARD_PATH_CAP, &mut HopCache::default());
        assert_eq!(out.paths, vec![(vec![0, 1, 2], 0)]);
        assert!(!out.incomplete && !out.truncated);
    }

    /// Projection drops the terminal, so two raw paths can project equal; the
    /// merged one keeps the LEAST restrictive conditionality, never the first.
    #[test]
    fn projected_twin_merge_keeps_least_restrictive() {
        use crate::engine::l5::conditionality::{CONDITIONAL, UNCONDITIONAL};
        let p = ProjPath::from_hops(vec![mk_hop("a")]);
        let (via, truncated, all, conds) = merge_normalize_via_paths(
            &[],
            &[],
            false,
            &[p.clone(), p],
            &[CONDITIONAL, UNCONDITIONAL],
            false,
            3,
        );
        assert_eq!(via.len(), 1);
        assert_eq!(all.len(), 1);
        assert_eq!(conds, vec![UNCONDITIONAL]);
        assert!(!truncated);
    }

    /// ENG-100: two DIFFERENT edges whose projected hops are equal give one
    /// candidate key, so their proofs count once toward the cap: proof keys hold
    /// each hop's JSON as an id interned by its text (`HopCache::json_id`), not one
    /// id per edge. Hand-stated precondition: `typed_edges` lists `A → H` twice
    /// (edges 1 and 2, two objects, one call site), so `Root → A → H` is found twice
    /// along distinct edges; `Root → A → B → H` is longer. With cap 2, counting the
    /// twins as two would spend the cap and lose the longer proof.
    ///
    /// DISCRIMINATION (2026-11-16): `json_id` interning `"{json}#{n}"` (a fresh id
    /// per edge) -> the longer proof is lost and the outcome is truncated.
    #[test]
    fn twin_hops_on_distinct_edges_share_one_key() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![insert_fact(
            "H",
            "direct",
            Some("op0"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        // 0: Root → A, 1 and 2: A → H (twins), 3: A → B, 4: B → H.
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "H", "cs-a1"),
            call_edge("A", "H", "cs-a1"),
            call_edge("A", "B", "cs-a2"),
            call_edge("B", "H", "cs-b"),
        ];
        let arena = &mut snap.pd_solution;
        let real = TempStateKind::Known(false);
        arena.states = vec![
            state("H", TempStateKind::ParameterDependent(0), true, 0..0),
            state("B", real.clone(), false, 0..1),
            state("A", real.clone(), false, 1..4),
            state("Root", real, false, 4..5),
        ];
        // Each link is (callee state, edge).
        arena.links = vec![(0, 4), (0, 1), (0, 2), (1, 3), (2, 0)];
        for (r, ix) in [("H", 0), ("B", 1), ("A", 2), ("Root", 3)] {
            arena.by_routine.insert(r.into(), vec![ix]);
        }
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let mut hc = HopCache::default();
        let texts: Vec<String> = [1, 2, 3]
            .iter()
            .map(|&e| {
                let memo = hc.get(&idx.typed_edges[e], &idx);
                memo.projected
                    .as_ref()
                    .expect("projects")
                    .json()
                    .to_string()
            })
            .collect();
        assert_eq!(
            texts[0], texts[1],
            "precondition: two edges, one projected JSON"
        );
        assert_ne!(
            texts[0], texts[2],
            "precondition: A → B projects differently"
        );
        let out = enumerate_proofs("Root", &f, &idx, 2, &mut HopCache::default());
        assert_eq!(
            out.paths,
            vec![(vec![0, 1], 0), (vec![0, 2], 0), (vec![0, 3, 4], 0)]
        );
        assert!(!out.truncated && !out.incomplete);
    }

    /// ENG-100, the other direction: two proofs of the SAME length whose hops
    /// project differently are two keys, never one. Hand-stated precondition:
    /// `Root → A`, then two different call sites `A → H` (`cs-a1`, `cs-a2`), so
    /// `Root → A → H` exists twice with different projected JSON, and `Root → A → B
    /// → H` is longer. The cap cuts at the next LEVEL, so with cap 2 the two distinct
    /// keys spend it and the longer proof is cut (`truncated`); merged into one key
    /// they would leave room for it.
    ///
    /// DISCRIMINATION (2026-11-16): `json_id` returning one id for every text ->
    /// the longer proof is returned too, not truncated.
    #[test]
    fn distinct_hops_of_equal_length_stay_two_keys() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![insert_fact(
            "H",
            "direct",
            Some("op0"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        // 0: Root → A, 1: A → H (cs-a1), 2: A → H (cs-a2), 3: A → B, 4: B → H.
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "H", "cs-a1"),
            call_edge("A", "H", "cs-a2"),
            call_edge("A", "B", "cs-a3"),
            call_edge("B", "H", "cs-b"),
        ];
        let arena = &mut snap.pd_solution;
        let real = TempStateKind::Known(false);
        arena.states = vec![
            state("H", TempStateKind::ParameterDependent(0), true, 0..0),
            state("B", real.clone(), false, 0..1),
            state("A", real.clone(), false, 1..4),
            state("Root", real, false, 4..5),
        ];
        // Each link is (callee state, edge).
        arena.links = vec![(0, 4), (0, 1), (0, 2), (1, 3), (2, 0)];
        for (r, ix) in [("H", 0), ("B", 1), ("A", 2), ("Root", 3)] {
            arena.by_routine.insert(r.into(), vec![ix]);
        }
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let mut hc = HopCache::default();
        let texts: Vec<String> = [1, 2]
            .iter()
            .map(|&e| {
                let memo = hc.get(&idx.typed_edges[e], &idx);
                memo.projected
                    .as_ref()
                    .expect("projects")
                    .json()
                    .to_string()
            })
            .collect();
        assert_ne!(
            texts[0], texts[1],
            "precondition: the two hops project differently"
        );
        let out = enumerate_proofs("Root", &f, &idx, 2, &mut HopCache::default());
        // The two distinct keys at length 2 reach the cap of 2, so the longer proof
        // (length 3) is cut and the outcome is truncated; one merged key would leave
        // room for it.
        assert_eq!(out.paths, vec![(vec![0, 1], 0), (vec![0, 2], 0)]);
        assert!(out.truncated, "the longer proof is cut by the cap");
    }

    /// Only DISTINCT proofs count toward the cap (#69 D3: dedup before the
    /// cap). Hand-stated precondition: every state has a twin (two producers of
    /// one fact, as a duplicated producer makes), so each proof is found twice.
    /// `Root → A → H` is short, `Root → A → B → H` longer. Counting twins, cap 2
    /// is spent on the short proof twice and the longer one is lost.
    #[test]
    fn twin_proofs_count_once_toward_the_cap() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![insert_fact(
            "H",
            "direct",
            Some("op0"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        // 0: Root → A, 1: A → H, 2: A → B, 3: B → H.
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "H", "cs-a1"),
            call_edge("A", "B", "cs-a2"),
            call_edge("B", "H", "cs-b"),
        ];
        let arena = &mut snap.pd_solution;
        let real = TempStateKind::Known(false);
        // Even states are one producer's, odd states its twin's.
        arena.states = vec![
            state("H", TempStateKind::ParameterDependent(0), true, 0..0),
            state("H", TempStateKind::ParameterDependent(0), true, 0..0),
            state("B", real.clone(), false, 0..1),
            state("B", real.clone(), false, 1..2),
            state("A", real.clone(), false, 2..4),
            state("A", real.clone(), false, 4..6),
            state("Root", real.clone(), false, 6..7),
            state("Root", real, false, 7..8),
        ];
        arena.links = vec![
            (0, 3),
            (1, 3),
            (0, 1),
            (2, 2),
            (1, 1),
            (3, 2),
            (4, 0),
            (5, 0),
        ];
        for (r, ixs) in [
            ("H", [0, 1]),
            ("B", [2, 3]),
            ("A", [4, 5]),
            ("Root", [6, 7]),
        ] {
            arena.by_routine.insert(r.into(), ixs.to_vec());
        }
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let out = enumerate_proofs("Root", &f, &idx, 2, &mut HopCache::default());
        assert_eq!(out.paths, vec![(vec![0, 1], 0), (vec![0, 2, 3], 0)]);
        assert!(!out.truncated && !out.incomplete);

        // Final panel F1-S1, the cut side: the twins are now two PRODUCERS on
        // the same edges, two distinct raw proofs with one candidate key. Both
        // are returned (the caller's twins), and they count once.
        snap.capability_facts.push(snap.capability_facts[0].clone());
        for s in [1, 3, 5, 7] {
            snap.pd_solution.states[s].producer_fact = 1;
        }
        let idx = build_fingerprint_indexes(&snap);
        let out = enumerate_proofs("Root", &f, &idx, 2, &mut HopCache::default());
        assert_eq!(
            out.paths,
            vec![
                (vec![0, 1], 0),
                (vec![0, 1], 1),
                (vec![0, 2, 3], 0),
                (vec![0, 2, 3], 1)
            ]
        );
        assert!(!out.truncated && !out.incomplete);
    }

    /// A capped witness is a PREFIX of the uncapped one (#69 D3: the cap
    /// applies in the global order). Hand-stated precondition: two root states
    /// share the first hop, and the FIRST root state's proof goes through the
    /// later edge (`cs-z` to `Hz`), so a cap taken in enumeration order keeps
    /// the proof the global order puts second.
    #[test]
    fn capped_proofs_are_a_prefix_of_the_uncapped_set() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![
            insert_fact(
                "Hz",
                "direct",
                Some("opz"),
                None,
                SnapTempState::ParameterDependent { parameter_index: 0 },
            ),
            insert_fact(
                "Hb",
                "direct",
                Some("opb"),
                None,
                SnapTempState::ParameterDependent { parameter_index: 0 },
            ),
        ];
        // 0: Root → A, 1: A → Hz, 2: A → Hb.
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "Hz", "cs-z"),
            call_edge("A", "Hb", "cs-b"),
        ];
        let arena = &mut snap.pd_solution;
        let real = TempStateKind::Known(false);
        let of = |producer_fact, s| crate::engine::l5::snapshot::StateNode { producer_fact, ..s };
        arena.states = vec![
            of(
                0,
                state("Hz", TempStateKind::ParameterDependent(0), true, 0..0),
            ),
            of(
                1,
                state("Hb", TempStateKind::ParameterDependent(0), true, 0..0),
            ),
            of(0, state("A", real.clone(), false, 0..1)),
            of(1, state("A", real.clone(), false, 1..2)),
            of(0, state("Root", real.clone(), false, 2..3)),
            of(1, state("Root", real, false, 3..4)),
        ];
        arena.links = vec![(0, 1), (1, 2), (2, 0), (3, 0)];
        for (r, ixs) in [("Hz", vec![0]), ("Hb", vec![1]), ("A", vec![2, 3])] {
            arena.by_routine.insert(r.into(), ixs);
        }
        arena.by_routine.insert("Root".into(), vec![4, 5]);
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let paths = |cap| -> Vec<String> {
            reconstruct_witness_paths(
                "Root",
                &f,
                &idx,
                cap,
                &mut HopCache::default(),
                &mut DagCache::default(),
                &CarrierCache::default(),
            )
            .paths
            .iter()
            .map(|p| witness_hops_json(&p.hops))
            .collect()
        };
        let all = paths(HARD_PATH_CAP);
        assert_eq!(all.len(), 2, "precondition: two proofs");
        assert!(all[0].contains("cs-b"), "precondition: {all:?}");
        assert_eq!(paths(1), all[..1]);
    }

    /// When the BFS and the proofs both pass `MAX_DEPTH`, the witness lists
    /// `depth-exceeded` once. Hand-stated precondition: a 69-edge chain
    /// `R0 → … → R69` whose last routine holds both an ordinary carrier (the
    /// BFS's terminal) and the producer (the proof's seed).
    #[test]
    fn a_limit_hit_by_bfs_and_proofs_is_listed_once() {
        const N: usize = 69;
        let mut snap = empty_snapshot();
        let last = format!("R{N}");
        snap.capability_facts = vec![
            insert_fact(
                &last,
                "direct",
                Some("op0"),
                None,
                SnapTempState::ParameterDependent { parameter_index: 0 },
            ),
            insert_fact(
                &last,
                "direct",
                Some("op1"),
                None,
                SnapTempState::Known { value: false },
            ),
        ];
        // Edge i: R{i} → R{i+1}. State j sits at R{N-j}; state 0 is the seed.
        snap.typed_edges = (0..N)
            .map(|i| call_edge(&format!("R{i}"), &format!("R{}", i + 1), &format!("c{i}")))
            .collect::<Vec<_>>()
            .into();
        let arena = &mut snap.pd_solution;
        arena.states.push(state(
            &last,
            TempStateKind::ParameterDependent(0),
            true,
            0..0,
        ));
        for j in 1..=N {
            arena.states.push(state(
                &format!("R{}", N - j),
                TempStateKind::Known(false),
                false,
                j - 1..j,
            ));
            arena.links.push((j - 1, N - j));
        }
        for j in 0..=N {
            arena
                .by_routine
                .insert(format!("R{}", N - j).into(), vec![j]);
        }
        let f = insert_fact(
            "R0",
            "inherited",
            None,
            Some("c0"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        assert!(
            enumerate_proofs("R0", &f, &idx, HARD_PATH_CAP, &mut HopCache::default())
                .diagnostics
                .iter()
                .any(|(k, _)| k == "depth-exceeded"),
            "precondition: the proofs pass MAX_DEPTH"
        );
        let out = reconstruct_witness_paths(
            "R0",
            &f,
            &idx,
            HARD_PATH_CAP,
            &mut HopCache::default(),
            &mut DagCache::default(),
            &CarrierCache::default(),
        );
        let depth = out
            .diagnostics
            .iter()
            .filter(|(k, _)| k == "depth-exceeded")
            .count();
        assert_eq!(depth, 1, "{:?}", out.diagnostics);
    }

    /// Two declarations of one routine id that SHARE their site ids are ONE
    /// producer: the solve seeds it once, and its short and its longer proof
    /// both survive cap 2. Engine limits B2: production gives each `#if` arm
    /// its own site ids, so the shared ids are stated by assignment
    /// (`assemble_and_resolve_inline_program_shared_site_ids`);
    /// `per_arm_declarations_are_one_producer_each` pins the production answer.
    #[test]
    fn duplicated_declaration_is_one_producer() {
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_shared_site_ids(
                &[("DupProducer.al".to_string(), DUP_PRODUCER_SRC.to_string())],
                "00000000-0000-0000-0000-00000000d1a2",
                false,
            );
        let named = |n: &str| -> Vec<&crate::program::model::workspace::ModelRoutine> {
            resolved
                .workspace
                .routines
                .iter()
                .filter(|r| r.name == n)
                .collect()
        };
        let h = named("H");
        assert_eq!(h.len(), 2, "precondition: two declarations of H");
        assert_eq!(h[0].id, h[1].id, "precondition: one routine id");
        assert_eq!(
            h[0].record_operations[0].id, h[1].record_operations[0].id,
            "precondition: the declarations share their insert's site id"
        );
        let snap = compose_snapshot(&resolved);
        let seeds = snap.pd_solution.states.iter().filter(|s| s.seed).count();
        assert_eq!(seeds, 1, "H's insert is one producer");
        let root = &named("Root")[0].stable_routine_id;
        let f = snap
            .capability_facts
            .iter()
            .find(|f| f.subject() == root && f.provenance() != "direct" && f.op() == "insert")
            .expect("Root inherits H's insert");
        let idx = build_fingerprint_indexes(&snap);
        let out = reconstruct_witness_paths(
            root,
            f,
            &idx,
            2,
            &mut HopCache::default(),
            &mut DagCache::default(),
            &CarrierCache::default(),
        );
        let lens: Vec<usize> = out.paths.iter().map(|p| p.hops.len()).collect();
        assert_eq!(lens, vec![3, 4], "Root→A→H and Root→A→B→H, each + terminal");
    }

    /// Engine limits B2 (per-arm ids, owner decision 2026-11-09): the two `#if`
    /// arms of `H` are two declarations that never coexist in one build, each
    /// with its own site id, so each arm's insert is its own producer (two
    /// seeds), and each cites its own arm's line. One producer per arm is the
    /// reading that matches BC: whichever arm a build compiles, its insert is
    /// the one that runs. Root still inherits an insert.
    #[test]
    fn per_arm_declarations_are_one_producer_each() {
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &[("DupProducer.al".to_string(), DUP_PRODUCER_SRC.to_string())],
                "00000000-0000-0000-0000-00000000d1a3",
            );
        let h: Vec<&crate::program::model::workspace::ModelRoutine> = resolved
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == "H")
            .collect();
        assert_eq!(h.len(), 2, "precondition: two declarations of H");
        assert_eq!(h[0].id, h[1].id, "precondition: one routine id");
        let ins = |r: &crate::program::model::workspace::ModelRoutine| {
            let o = &r.record_operations[0];
            (o.id.clone(), o.source_anchor.start_line)
        };
        let (a, b) = (ins(h[0]), ins(h[1]));
        assert_ne!(a.0, b.0, "each arm's insert has its own site id");
        let lines = |text: &str| -> Vec<u32> {
            DUP_PRODUCER_SRC
                .lines()
                .enumerate()
                .filter(|(_, l)| l.contains(text))
                .map(|(i, _)| i as u32)
                .collect()
        };
        assert_eq!(
            vec![a.1, b.1],
            lines("R.Insert();"),
            "each insert cites its own arm's (0-based) line"
        );
        let snap = compose_snapshot(&resolved);
        let seeds = snap.pd_solution.states.iter().filter(|s| s.seed).count();
        assert_eq!(seeds, 2, "one producer per arm");
        let root = &resolved
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Root")
            .unwrap()
            .stable_routine_id;
        assert!(
            snap.capability_facts
                .iter()
                .any(|f| f.subject() == root && f.provenance() != "direct" && f.op() == "insert"),
            "Root inherits H's insert"
        );
    }

    const DUP_PRODUCER_SRC: &str = r#"
table 50410 "Dup Tab"
{
    fields
    {
        field(1; K; Integer) { }
    }
}

codeunit 50410 DupProducer
{
    procedure Root()
    var
        Row: Record "Dup Tab";
    begin
        A(Row);
    end;

    procedure A(var R: Record "Dup Tab")
    begin
        H(R);
        B(R);
    end;

    procedure B(var R: Record "Dup Tab")
    begin
        H(R);
    end;

#if CLEAN25
    procedure H(var R: Record "Dup Tab")
    begin
        R.Insert();
    end;
#else
    procedure H(var R: Record "Dup Tab")
    begin
        R.Insert();
    end;
#endif
}
"#;

    // -----------------------------------------------------------------------
    // #97 — the ORDINARY witness: a capped witness is the prefix of the
    // uncapped one in reported order. Every snapshot below has no proof arena,
    // so only the DAG finds paths.
    // -----------------------------------------------------------------------

    /// An ordinary (physical, non-parameter-dependent) carrier: a direct
    /// insert into T with temp state `Known(false)`.
    fn ordinary_carrier(subject: &str, op: &str) -> Fact {
        insert_fact(
            subject,
            "direct",
            Some(op),
            None,
            SnapTempState::Known { value: false },
        )
    }

    /// One witness of Root's inherited insert into T (first hop at
    /// `cs-root`), with fresh caches: (paths as raw JSON, truncated,
    /// incomplete).
    fn ordinary_witness(snap: &CapabilitySnapshot, cap: usize) -> (Vec<String>, bool, bool) {
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(snap);
        let out = reconstruct_witness_paths(
            "Root",
            &f,
            &idx,
            cap,
            &mut HopCache::default(),
            &mut DagCache::default(),
            &CarrierCache::default(),
        );
        let paths = out
            .paths
            .iter()
            .map(|p| witness_hops_json(&p.hops))
            .collect();
        (paths, out.truncated, out.incomplete)
    }

    /// #97's shape: A calls `Hz` at `cs-a` and `Hb` at `cs-z`, both ordinary
    /// writers of T. `edge_compare` puts `Hz` first (by callsite), but the key
    /// order puts `Hb` first (the hop JSON compares the routine id first).
    /// Every capped witness must be the prefix of the uncapped one.
    #[test]
    fn capped_ordinary_witness_is_a_prefix_of_the_uncapped_one() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("Hz", "opz"), ordinary_carrier("Hb", "opb")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "Hz", "cs-a"),
            call_edge("A", "Hb", "cs-z"),
        ];
        let (all, all_truncated, all_incomplete) = ordinary_witness(&snap, HARD_PATH_CAP);
        assert_eq!(all.len(), 2, "precondition: two paths {all:?}");
        assert!(!all_truncated && !all_incomplete);
        assert!(
            all[0].contains("\"Hb\"") && all[1].contains("\"Hz\""),
            "precondition: the sort puts Hb first: {all:?}"
        );
        for k in 1..=all.len() {
            let (capped, truncated, incomplete) = ordinary_witness(&snap, k);
            assert!(!incomplete, "cap {k}");
            assert_eq!(capped, all[..k], "cap {k}");
            assert_eq!(truncated, k < all.len(), "cap {k}");
        }
    }

    /// Exactly `cap` paths and a dead branch: A calls the carrier H at `cs-a`
    /// and D at `cs-b`; D only calls back to its ancestor A. D leads to no
    /// path, so cap 1 is not truncated.
    #[test]
    fn capped_ordinary_witness_at_exactly_the_cap_is_not_truncated() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("H", "oph")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "H", "cs-a"),
            call_edge("A", "D", "cs-b"),
            call_edge("D", "A", "cs-d"),
        ];
        let (all, all_truncated, _) = ordinary_witness(&snap, HARD_PATH_CAP);
        assert_eq!(all.len(), 1, "precondition: one path {all:?}");
        assert!(!all_truncated);
        let (capped, truncated, incomplete) = ordinary_witness(&snap, 1);
        assert!(!incomplete);
        assert_eq!(capped, all);
        assert!(!truncated, "exactly cap paths exist");
    }

    /// Opaque diagnostics of kept paths only: cap 2, seeds A (a carrier), Y
    /// and Z (opaque boundaries), all one projected hop, in that key order.
    /// The cap keeps A and Y: exactly one opaque diagnostic, for Y.
    #[test]
    fn capped_ordinary_witness_reports_opaque_boundaries_of_kept_paths_only() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("A", "opa")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("Root", "Y", "cs-root"),
            call_edge("Root", "Z", "cs-root"),
        ];
        let opaque = |s: &str| crate::engine::l5::snapshot::SnapshotCoverageRecord {
            subject: s.to_string(),
            direct_status: "unknown".into(),
            inherited_status: "unknown".into(),
            reasons: vec![],
            unknown_targets: vec![],
        };
        snap.coverage = vec![opaque("Y"), opaque("Z")].into();
        let f = insert_fact(
            "Root",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let out = reconstruct_witness_paths(
            "Root",
            &f,
            &idx,
            2,
            &mut HopCache::default(),
            &mut DagCache::default(),
            &CarrierCache::default(),
        );
        assert_eq!(chains(&out), vec!["A", "Y(opaque)"]);
        assert!(out.truncated && !out.incomplete);
        let opaque_diags: Vec<_> = out
            .diagnostics
            .iter()
            .filter(|(k, _)| k == "opaque-or-unresolved-boundary")
            .collect();
        assert_eq!(
            opaque_diags,
            vec![&(
                "opaque-or-unresolved-boundary".to_string(),
                Some("Y".to_string())
            )],
            "only the kept path's boundary: {:?}",
            out.diagnostics
        );
    }

    /// Root publishes `EV`; each name in `subs` is a subscriber. Returns the
    /// witness of Root's inherited, event-first insert into T at `cap`.
    fn event_witness(
        snap: &mut CapabilitySnapshot,
        subs: &[&str],
        cap: usize,
    ) -> WitnessOutcomeExt {
        const EV: &str = "app/Codeunit/1/event/onx";
        for s in subs {
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(event_edge("Root", s, EV));
        }
        let mut f = insert_fact(
            "Root",
            "inherited",
            None,
            None,
            SnapTempState::Known { value: false },
        )
        .fields();
        f.witness_first_hop_event_id = Some(EV.to_string());
        let f: Fact = f.into();
        let idx = build_fingerprint_indexes(snap);
        reconstruct_witness_paths(
            "Root",
            &f,
            &idx,
            cap,
            &mut HopCache::default(),
            &mut DagCache::default(),
            &CarrierCache::default(),
        )
    }

    fn opaque_coverage(s: &str) -> crate::engine::l5::snapshot::SnapshotCoverageRecord {
        crate::engine::l5::snapshot::SnapshotCoverageRecord {
            subject: s.to_string(),
            direct_status: "unknown".into(),
            inherited_status: "unknown".into(),
            reasons: vec![],
            unknown_targets: vec![],
        }
    }

    /// #98 CR1: an opaque subscriber O (coverage `unknown`, no out-edge, no
    /// direct fact) beside the writing subscriber W. O cannot reach a
    /// carrier, so it is no witness of W's write: an event first hop has no
    /// opaque seeds (A1-19). Otherwise O's one-hop boundary path would take
    /// cap 1 and W's would set `truncated`.
    #[test]
    fn event_first_hop_does_not_seed_an_opaque_subscriber() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("W", "opw")];
        snap.coverage = vec![opaque_coverage("O")].into();
        let out = event_witness(&mut snap, &["O", "W"], 1);
        assert_eq!(out.paths.len(), 1, "{:?}", out.diagnostics);
        let path = witness_hops_json(&out.paths[0].hops);
        assert!(
            path.contains("\"W\"") && !path.contains("\"O\""),
            "the path goes through W: {path}"
        );
        assert!(
            !out.diagnostics
                .iter()
                .any(|(k, _)| k == "opaque-or-unresolved-boundary"),
            "{:?}",
            out.diagnostics
        );
        assert!(!out.truncated, "{:?}", out.diagnostics);
        assert!(!out.incomplete, "{:?}", out.diagnostics);
    }

    /// #98 CR1: a non-writing subscriber N with an out-edge (to X, which
    /// reaches no carrier) beside the writer W. Only carrier paths are read,
    /// so N gives no path, and cap 1 is not truncated.
    #[test]
    fn event_first_hop_subscriber_that_cannot_reach_the_write_gives_no_path() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![call_edge("N", "X", "cs-n")];
        let out = event_witness(&mut snap, &["N", "W"], 1);
        assert_eq!(chains(&out), vec!["W"]);
        assert!(!out.truncated && !out.incomplete, "{:?}", out.diagnostics);
    }

    /// #98 CR1, the all-pruned case: the event edge exists but no subscriber
    /// reaches a carrier. The first hop WAS found, so the honest diagnostic is
    /// `terminal-not-found`, not `first-hop-not-found` nor an opaque boundary.
    #[test]
    fn event_first_hop_with_every_subscriber_pruned_is_terminal_not_found() {
        let mut snap = empty_snapshot();
        snap.coverage = vec![opaque_coverage("O")].into();
        let out = event_witness(&mut snap, &["O"], HARD_PATH_CAP);
        assert!(out.paths.is_empty());
        assert!(out.incomplete);
        assert_eq!(
            out.diagnostics,
            vec![("terminal-not-found".to_string(), None)]
        );
    }

    // -----------------------------------------------------------------------
    // #160 step 6 D8 (spec §14.3): the DAG witness. Every snapshot below is
    // hand-stated; `Root`'s inherited fact enters at `cs-root` unless a test
    // says otherwise.
    // -----------------------------------------------------------------------

    /// `Root`'s inherited physical insert into T, first hop at `cs`.
    fn root_insert(cs: &str) -> Fact {
        insert_fact(
            "Root",
            "inherited",
            None,
            Some(cs),
            SnapTempState::Known { value: false },
        )
    }

    /// One witness of `f` at `Root`, fresh caches.
    fn witness_of(snap: &CapabilitySnapshot, f: &Fact, cap: usize) -> WitnessOutcomeExt {
        let idx = build_fingerprint_indexes(snap);
        reconstruct_witness_paths(
            "Root",
            f,
            &idx,
            cap,
            &mut HopCache::default(),
            &mut DagCache::default(),
            &CarrierCache::default(),
        )
    }

    /// Each path as its routine chain (`A>W`), `(opaque)` for a path with no
    /// terminal.
    fn chains(o: &WitnessOutcomeExt) -> Vec<String> {
        o.paths
            .iter()
            .map(|p| {
                let mut s = p
                    .hops
                    .iter()
                    .filter_map(|h| h.routine_id())
                    .collect::<Vec<_>>()
                    .join(">");
                if !matches!(
                    p.hops.last().map(|h| &**h),
                    Some(WitnessHop::Terminal { .. })
                ) {
                    s.push_str("(opaque)");
                }
                s
            })
            .collect()
    }

    fn has_diag(o: &WitnessOutcomeExt, kind: &str) -> bool {
        o.diagnostics.iter().any(|(k, _)| k == kind)
    }

    /// W1 shortest only: A reaches the carrier W1 directly and the carrier W2
    /// through B. Only the path to the carrier at `dmin` is a witness.
    #[test]
    fn w1_dag_witness_is_the_shortest_path_only() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("W1", "op1"), ordinary_carrier("W2", "op2")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "W1", "cs-a1"),
            call_edge("A", "B", "cs-a2"),
            call_edge("B", "W2", "cs-b"),
        ];
        let out = witness_of(&snap, &root_insert("cs-root"), HARD_PATH_CAP);
        assert_eq!(chains(&out), vec!["A>W1"], "{:?}", out.diagnostics);
        assert!(!out.truncated && !out.incomplete);
    }

    /// W2 all shortest: X reaches W through A and through B, both at `dmin`.
    #[test]
    fn w2_dag_witness_keeps_every_shortest_path() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "X", "cs-root"),
            call_edge("X", "A", "cs-xa"),
            call_edge("X", "B", "cs-xb"),
            call_edge("A", "W", "cs-a"),
            call_edge("B", "W", "cs-b"),
        ];
        let out = witness_of(&snap, &root_insert("cs-root"), HARD_PATH_CAP);
        assert_eq!(chains(&out), vec!["X>A>W", "X>B>W"]);
        assert!(!out.truncated && !out.incomplete);
    }

    /// `k` diamonds under `cs-root`: `N{i}` reaches `N{i+1}` through `a{i}` and
    /// `b{i}`, and the carrier is `N{k}`: 2^k shortest paths.
    fn diamond_ladder(k: usize) -> CapabilitySnapshot {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier(&format!("N{k:02}"), "opw")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) =
            vec![call_edge("Root", "N00", "cs-root")];
        for i in 0..k {
            let (n, next) = (format!("N{i:02}"), format!("N{:02}", i + 1));
            for side in ["a", "b"] {
                let mid = format!("{side}{i:02}");
                let edges = std::sync::Arc::make_mut(&mut snap.typed_edges);
                edges.push(call_edge(&n, &mid, &format!("cs-{side}{i:02}")));
                edges.push(call_edge(&mid, &next, &format!("cs-{side}n{i:02}")));
            }
        }
        snap
    }

    /// `n` parallel branches `F → c{j} → W`: `n` shortest paths.
    fn fan(n: usize) -> CapabilitySnapshot {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![call_edge("Root", "F", "cs-root")];
        for j in 0..n {
            let c = format!("c{j}");
            let edges = std::sync::Arc::make_mut(&mut snap.typed_edges);
            edges.push(call_edge("F", &c, &format!("cs-f{j}")));
            edges.push(call_edge(&c, "W", &format!("cs-c{j}")));
        }
        snap
    }

    /// W4 truncation at the CALLER's cap: exactly `cap` shortest paths are not
    /// truncated, `cap + 1` are (digest's 256, the fingerprint query's 3).
    #[test]
    fn w4_dag_truncates_at_the_callers_cap() {
        let f = root_insert("cs-root");
        let run = |snap: &CapabilitySnapshot, cap: usize| {
            let out = witness_of(snap, &f, cap);
            let limit = out
                .diagnostics
                .iter()
                .any(|d| d == &("path-limit-reached".to_string(), Some(format!("cap={cap}"))));
            (out.paths.len(), out.truncated, limit)
        };
        assert_eq!(run(&diamond_ladder(8), HARD_PATH_CAP), (256, false, false));
        assert_eq!(run(&diamond_ladder(9), HARD_PATH_CAP), (256, true, true));
        assert_eq!(run(&fan(3), 3), (3, false, false));
        assert_eq!(run(&fan(4), 3), (3, true, true));
    }

    /// W4c opaque and carrier tie: the opaque seeds `Y` and `Z` and the carrier
    /// `A` all project to one hop; `A`'s hop JSON sorts first, so cap 1 keeps
    /// the carrier path, and the opaque candidates truncate. (Two opaque seeds,
    /// so an opaque-first walk fills `cap + 1` without `A`.)
    #[test]
    fn w4c_carrier_and_opaque_tie_is_ordered_by_projected_json() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("A", "opa")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("Root", "Y", "cs-root"),
            call_edge("Root", "Z", "cs-root"),
        ];
        snap.coverage = vec![opaque_coverage("Y"), opaque_coverage("Z")].into();
        let out = witness_of(&snap, &root_insert("cs-root"), 1);
        assert_eq!(chains(&out), vec!["A"], "{:?}", out.diagnostics);
        assert!(out.truncated);
        assert!(!has_diag(&out, "opaque-or-unresolved-boundary"));
    }

    /// W5 no state budget: A fans out to `MAX_STATES` siblings that only call
    /// back to A, before `Z` (its call site sorts last), whose callee W is the
    /// carrier. The old search spent its whole budget on the siblings.
    #[test]
    fn w5_dag_witness_has_no_state_budget() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "Z", "cs-z"),
            call_edge("Z", "W", "cs-zw"),
        ];
        for i in 0..MAX_STATES {
            let sib = format!("I{i:05}");
            let edges = std::sync::Arc::make_mut(&mut snap.typed_edges);
            edges.push(call_edge("A", &sib, &format!("cs-m{i:05}")));
            edges.push(call_edge(&sib, "A", &format!("cs-n{i:05}")));
        }
        let out = witness_of(&snap, &root_insert("cs-root"), HARD_PATH_CAP);
        assert_eq!(chains(&out), vec!["A>Z>W"], "{:?}", out.diagnostics);
        assert!(!has_diag(&out, "state-limit-exceeded"));
        assert!(!out.incomplete);
    }

    /// A call chain `Root → R1 → … → R{n}`, first hop `c0`.
    fn chain_snapshot(n: usize) -> CapabilitySnapshot {
        let mut snap = empty_snapshot();
        std::sync::Arc::make_mut(&mut snap.typed_edges).push(call_edge("Root", "R1", "c0"));
        for i in 1..n {
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(call_edge(
                &format!("R{i}"),
                &format!("R{}", i + 1),
                &format!("c{i}"),
            ));
        }
        snap
    }

    /// W6 depth limit: the only carrier sits at distance 66, past `MAX_DEPTH`:
    /// `depth-exceeded` and `incomplete`, not `terminal-not-found`.
    #[test]
    fn w6_carrier_past_max_depth_is_depth_exceeded() {
        let mut snap = chain_snapshot(66);
        snap.capability_facts = vec![ordinary_carrier("R66", "opw")];
        let out = witness_of(&snap, &root_insert("c0"), HARD_PATH_CAP);
        assert!(out.paths.is_empty());
        assert!(out.incomplete);
        assert!(
            out.diagnostics.contains(&(
                "depth-exceeded".to_string(),
                Some(format!("maxDepth={MAX_DEPTH}"))
            )),
            "{:?}",
            out.diagnostics
        );
        assert!(!has_diag(&out, "terminal-not-found"));
    }

    /// W6b the depth limit is per fact. `A` reaches the carrier W at distance
    /// 2, and a 70-node branch `L1 … L70` that ends at W again and at X, the
    /// only carrier of a second fact (a modify).
    #[test]
    fn w6b_depth_exceeded_is_per_fact() {
        let mut snap = empty_snapshot();
        let mut modify_x = ordinary_carrier("X", "opx").fields();
        modify_x.op = "modify".to_string();
        snap.capability_facts = vec![ordinary_carrier("W", "opw"), modify_x.into()];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("A", "W", "cs-aw"),
            call_edge("A", "L01", "cs-al"),
            call_edge("L70", "W", "cs-lw"),
            call_edge("L70", "X", "cs-lx"),
        ];
        for i in 1..70 {
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(call_edge(
                &format!("L{i:02}"),
                &format!("L{:02}", i + 1),
                &format!("cs-l{i:02}"),
            ));
        }
        // (a) a found witness never carries the depth diagnostic.
        let a = witness_of(&snap, &root_insert("cs-root"), HARD_PATH_CAP);
        assert_eq!(chains(&a), vec!["A>W"]);
        assert!(!has_diag(&a, "depth-exceeded"), "{:?}", a.diagnostics);
        assert!(!a.incomplete);
        // (b) the second fact's only carrier is past `MAX_DEPTH`: it alone
        // carries the diagnostic.
        let mut b_fact = root_insert("cs-root").fields();
        b_fact.op = "modify".to_string();
        let b = witness_of(&snap, &b_fact.into(), HARD_PATH_CAP);
        assert!(b.paths.is_empty());
        assert!(has_diag(&b, "depth-exceeded"), "{:?}", b.diagnostics);
    }

    /// W7 conditionality over the shortest witnesses, read through digest: the
    /// shortest path `R → A → W` enters W at a conditional call site; the
    /// longer `R → A → B → W`, and `R → A → B → W2` into a second writer, are
    /// unguarded. The effect is `conditional`.
    #[test]
    fn w7_conditionality_is_read_over_the_shortest_witnesses() {
        use crate::engine::l5::snapshot::{SnapshotCallsiteEvidence, SnapshotOperationEvidence};
        let mut snap = empty_snapshot();
        for id in ["R#1", "A#1", "B#1", "W#1", "W2#1"] {
            let ids = std::sync::Arc::make_mut(&mut snap.identities);
            ids.stable_ids.push(id.to_string());
            ids.display_names.push(id.to_string());
        }
        let mut inherited = root_insert("cs1").fields();
        inherited.subject = "R#1".to_string();
        snap.capability_facts = vec![
            ordinary_carrier("W#1", "opw"),
            ordinary_carrier("W2#1", "opw2"),
            inherited.into(),
        ];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("R#1", "A#1", "cs1"),
            call_edge("A#1", "W#1", "csG"),
            call_edge("A#1", "B#1", "csU1"),
            call_edge("B#1", "W#1", "csU2"),
            call_edge("B#1", "W2#1", "csU3"),
        ];
        let cs = |id: &str, routine: &str, ctx: &str| SnapshotCallsiteEvidence {
            callsite_id: id.to_string(),
            routine: routine.into(),
            source_file: "su".into(),
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 1,
            callee_display: id.to_string(),
            control_context: Some(ctx.into()),
            order: None,
            under_asserterror: None,
        };
        snap.callsite_index = vec![
            cs("cs1", "R#1", "top-level"),
            cs("csG", "A#1", "conditional"),
            cs("csU1", "A#1", "top-level"),
            cs("csU2", "B#1", "top-level"),
            cs("csU3", "B#1", "top-level"),
        ];
        let op = |id: &str, routine: &str| SnapshotOperationEvidence {
            operation_id: id.to_string(),
            routine: routine.into(),
            source_file: "su".into(),
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 1,
            display_text: "Rec.Insert()".to_string(),
            control_context: Some("top-level".into()),
            order: None,
            under_asserterror: None,
        };
        snap.operation_index = vec![op("opw", "W#1"), op("opw2", "W2#1")];
        let entries = digest_query(&snap, &["R#1".to_string()], None, None, false);
        let effects = &entries[0].effects;
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert_eq!(
            effects[0].conditionality,
            crate::engine::l5::conditionality::CONDITIONAL
        );
        assert_eq!(effects[0].via_paths.len(), 1, "one witness, the shortest");
    }

    /// Equal-JSON parallel edges fold into one candidate's conditionality. S
    /// fires T's trigger through two operations with no anchor, so the two
    /// hops have equal JSON (a trigger hop's JSON leaves out the operation and
    /// `fires`): one witness `R → S → T`. The first operation is conditional,
    /// the second top-level; the least restrictive wins, as the all-paths
    /// merge kept it.
    #[test]
    fn equal_json_parallel_edges_fold_into_the_candidates_conditionality() {
        use crate::engine::l5::snapshot::{SnapshotCallsiteEvidence, SnapshotOperationEvidence};
        let mut snap = empty_snapshot();
        for id in ["R#1", "S#1", "T#1"] {
            let ids = std::sync::Arc::make_mut(&mut snap.identities);
            ids.stable_ids.push(id.to_string());
            ids.display_names.push(id.to_string());
        }
        let mut inherited = root_insert("cs1").fields();
        inherited.subject = "R#1".to_string();
        snap.capability_facts = vec![ordinary_carrier("T#1", "opw"), inherited.into()];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("R#1", "S#1", "cs1"),
            trigger_edge("S#1", "T#1", "opC"),
            trigger_edge("S#1", "T#1", "opU"),
        ];
        snap.callsite_index = vec![SnapshotCallsiteEvidence {
            callsite_id: "cs1".to_string(),
            routine: "R#1".into(),
            source_file: "su".into(),
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 1,
            callee_display: "S".to_string(),
            control_context: Some("top-level".into()),
            order: None,
            under_asserterror: None,
        }];
        let op = |id: &str, routine: &str, ctx: &str| SnapshotOperationEvidence {
            operation_id: id.to_string(),
            routine: routine.into(),
            source_file: "su".into(),
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 1,
            display_text: "Rec.Insert()".to_string(),
            control_context: Some(ctx.into()),
            order: None,
            under_asserterror: None,
        };
        snap.operation_index = vec![
            op("opC", "S#1", "conditional"),
            op("opU", "S#1", "top-level"),
            op("opw", "T#1", "top-level"),
        ];
        let entries = digest_query(&snap, &["R#1".to_string()], None, None, false);
        let effects = &entries[0].effects;
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert_eq!(
            effects[0].via_paths.len(),
            1,
            "precondition: one projected path"
        );
        assert_eq!(
            effects[0].conditionality,
            crate::engine::l5::conditionality::UNCONDITIONAL
        );
    }

    /// W9 opaque seeds. Seeds: the carrier A, the opaque Z, and M, which
    /// reaches the non-seed opaque O and the carrier W. Z counts toward
    /// `cap + 1` and is reported only when kept; O is never reported. A fact
    /// with no carrier anywhere is witnessed by its opaque seed alone.
    #[test]
    fn w9_opaque_seeds_are_candidates_and_other_opaque_nodes_are_not() {
        let mut snap = empty_snapshot();
        snap.capability_facts = vec![ordinary_carrier("A", "opa"), ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("Root", "M", "cs-root"),
            call_edge("Root", "Z", "cs-root"),
            call_edge("M", "O", "cs-mo"),
            call_edge("M", "W", "cs-mw"),
        ];
        snap.coverage = vec![opaque_coverage("O"), opaque_coverage("Z")].into();
        let f = root_insert("cs-root");
        let capped = witness_of(&snap, &f, 1);
        assert_eq!(chains(&capped), vec!["A"]);
        assert!(capped.truncated, "Z counts toward cap + 1");
        assert!(!has_diag(&capped, "opaque-or-unresolved-boundary"));
        let all = witness_of(&snap, &f, HARD_PATH_CAP);
        assert_eq!(chains(&all), vec!["A", "Z(opaque)"]);
        assert!(!all.truncated);
        let opaque: Vec<_> = all
            .diagnostics
            .iter()
            .filter(|(k, _)| k == "opaque-or-unresolved-boundary")
            .collect();
        assert_eq!(
            opaque,
            vec![&(
                "opaque-or-unresolved-boundary".to_string(),
                Some("Z".to_string())
            )]
        );
        // O beside the carrier W, both below M at `dmin = 2`: the walk enters
        // M, and O is still not reported.
        let mut beside = empty_snapshot();
        beside.capability_facts = vec![ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut beside.typed_edges) = vec![
            call_edge("Root", "M", "cs-root"),
            call_edge("M", "O", "cs-mo"),
            call_edge("M", "W", "cs-mw"),
        ];
        beside.coverage = vec![opaque_coverage("O")].into();
        let out = witness_of(&beside, &f, HARD_PATH_CAP);
        assert_eq!(chains(&out), vec!["M>W"]);
        assert!(!has_diag(&out, "opaque-or-unresolved-boundary"));
        // A4-01: no carrier anywhere; the opaque seed is the one witness.
        let mut lone = empty_snapshot();
        lone.typed_edges = vec![call_edge("Root", "Z", "cs-root")].into();
        lone.coverage = vec![opaque_coverage("Z")].into();
        let out = witness_of(&lone, &f, HARD_PATH_CAP);
        assert_eq!(chains(&out), vec!["Z(opaque)"]);
        assert!(has_diag(&out, "opaque-or-unresolved-boundary"));
    }

    /// W3 one DAG per (root, first hop): two facts of Root enter at `cs1`, one
    /// at `cs2`; three witnesses build two DAGs.
    #[test]
    fn w3_one_dag_per_root_and_first_hop() {
        let mut snap = empty_snapshot();
        let mut modify_w = ordinary_carrier("W", "opm").fields();
        modify_w.op = "modify".to_string();
        snap.capability_facts = vec![ordinary_carrier("W", "opw"), modify_w.into()];
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            call_edge("Root", "A", "cs1"),
            call_edge("Root", "B", "cs2"),
            call_edge("A", "W", "cs-a"),
            call_edge("B", "W", "cs-b"),
        ];
        let mut modify_cs1 = root_insert("cs1").fields();
        modify_cs1.op = "modify".to_string();
        let facts = [root_insert("cs1"), modify_cs1.into(), root_insert("cs2")];
        let idx = build_fingerprint_indexes(&snap);
        let (mut hops, mut dags) = (HopCache::default(), DagCache::default());
        let carriers = CarrierCache::default();
        DAG_BUILDS.with(|c| c.set(0));
        for f in &facts {
            let out = reconstruct_witness_paths(
                "Root",
                f,
                &idx,
                HARD_PATH_CAP,
                &mut hops,
                &mut dags,
                &carriers,
            );
            assert_eq!(out.paths.len(), 1, "precondition: each fact is witnessed");
        }
        assert_eq!(DAG_BUILDS.with(|c| c.get()), 2);
    }

    /// W4b's oracle key: (projected length, projected hop JSONs, end key).
    type W4bKey = (usize, Vec<String>, &'static str);

    /// W4b's brute-force oracle: every walk from Root's first hop (edges with
    /// a hop, never entering Root) of length `dmin` that ends at a carrier, plus
    /// each opaque call-site seed, keyed and deduplicated by key, in key order.
    /// A walk of length `dmin` to a carrier is a shortest path (a shorter one
    /// would make `dmin` smaller), so no DAG is needed. Every hop must project
    /// (projected length = DAG depth).
    fn w4b_oracle(snap: &CapabilitySnapshot, f: &Fact) -> Vec<W4bKey> {
        let idx = build_fingerprint_indexes(snap);
        let json = |e: &SnapshotGraphEdge| -> String {
            let from = edge_from(e);
            let display = idx
                .routine_display_by_id
                .get(from)
                .cloned()
                .unwrap_or_else(|| from.to_string());
            let hop = edge_to_hop(e, &idx).expect("a walked edge has a hop");
            query_hop_json(&project_hop(&hop, from, &display, &idx).expect("every hop projects"))
        };
        let carrier = |r: &str| {
            idx.direct_facts_by_routine
                .get(r)
                .is_some_and(|ds| ds.iter().any(|d| is_bfs_carrier(d, f)))
        };
        let seeds: Vec<&SnapshotGraphEdge> = idx.outgoing_edges["Root"]
            .iter()
            .copied()
            .filter(|e| is_first_hop(e, f) && edge_has_hop(e))
            .collect();
        // Every walk of length `len`, as its edges.
        fn walks<'e>(
            idx: &FingerprintIndexes<'e>,
            prefix: &mut Vec<&'e SnapshotGraphEdge>,
            len: usize,
            out: &mut Vec<Vec<&'e SnapshotGraphEdge>>,
        ) {
            if prefix.len() == len {
                out.push(prefix.clone());
                return;
            }
            let at = edge_to(prefix.last().expect("a seed")).expect("a hop edge has a target");
            for &e in idx.outgoing_edges.get(at).into_iter().flatten() {
                if edge_has_hop(e) && edge_to(e) != Some("Root") {
                    prefix.push(e);
                    walks(idx, prefix, len, out);
                    prefix.pop();
                }
            }
        }
        let mut keys: Vec<W4bKey> = Vec::new();
        for len in 1..=8 {
            let mut all = Vec::new();
            for &s in &seeds {
                walks(&idx, &mut vec![s], len, &mut all);
            }
            let found: Vec<_> = all
                .into_iter()
                .filter(|w| carrier(edge_to(w.last().unwrap()).unwrap()))
                .collect();
            if !found.is_empty() {
                for w in found {
                    keys.push((w.len(), w.iter().map(|e| json(e)).collect(), "carrier"));
                }
                break;
            }
        }
        for &s in &seeds {
            let to = edge_to(s).unwrap();
            let opaque = !idx.outgoing_edges.contains_key(to)
                && !idx.direct_facts_by_routine.contains_key(to)
                && idx
                    .coverage_by_routine
                    .get(to)
                    .is_some_and(|c| c.direct_status == "unknown");
            if opaque {
                keys.push((1, vec![json(s)], "opaque"));
            }
        }
        keys.sort();
        keys.dedup();
        keys
    }

    /// The witness's candidate keys, in its order.
    fn w4b_keys(o: &WitnessOutcomeExt) -> Vec<W4bKey> {
        let projected = o.projected.as_ref().expect("a case-C witness");
        o.paths
            .iter()
            .zip(projected)
            .map(|(p, q)| {
                let end = if matches!(
                    p.hops.last().map(|h| &**h),
                    Some(WitnessHop::Terminal { .. })
                ) {
                    "carrier"
                } else {
                    "opaque"
                };
                (
                    q.0.len(),
                    q.0.iter().map(|h| h.json().to_string()).collect(),
                    end,
                )
            })
            .collect()
    }

    fn object_run_edge(from: &str, to: &str, cs: &str) -> SnapshotGraphEdge {
        SnapshotGraphEdge::ObjectRunResolved {
            kind: "object-run-resolved",
            callsite_id: cs.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            target_object: format!("obj-{to}"),
            object_type: "Codeunit".to_string(),
            fires: None,
            source_anchor: anchor(from),
            edge_id: format!("e-{cs}"),
        }
    }

    /// W4b key order and distinctness (spec §14.3.1 item 4): at every cap, the
    /// witness is exactly the oracle's first `cap` keys in order, truncated iff
    /// the oracle has more. Rule B is off on the cut, so the boundary fixtures
    /// (the spec's (3) boundary arm and (4)) belong to Task 2b-2.
    #[test]
    fn w4b_trie_walk_equals_the_brute_force_key_order() {
        let mut fixtures: Vec<(&str, CapabilitySnapshot)> = Vec::new();
        // (1) Reconverging diamonds (a call and an object run into M, two
        // event dispatches out of M) and two carriers: 6 candidates.
        let mut s1 = empty_snapshot();
        s1.capability_facts = vec![ordinary_carrier("W1", "op1"), ordinary_carrier("W2", "op2")];
        *std::sync::Arc::make_mut(&mut s1.typed_edges) = vec![
            call_edge("Root", "S", "cs-root"),
            call_edge("S", "a", "cs-sa"),
            object_run_edge("S", "b", "cs-sb"),
            call_edge("a", "M", "cs-am"),
            call_edge("b", "M", "cs-bm"),
            event_edge("M", "P1", "app/Codeunit/1/event/onx"),
            event_edge("M", "P2", "app/Codeunit/1/event/onx"),
            call_edge("P1", "W1", "cs-p1w1"),
            call_edge("P2", "W1", "cs-p2w1"),
            call_edge("P1", "W2", "cs-p1w2"),
        ];
        fixtures.push(("(1) diamonds", s1));
        // (2) Two edges with EQUAL projected JSON (two trigger edges, no
        // anchor, from S to T). Equal JSON implies the same `toRoutineId`, so
        // equal-JSON edges are parallel edges into one node. A walk over edges
        // instead of the trie doubles T's paths, which then take the slots of
        // V's later one (an object run sorts after a trigger).
        let mut s2 = empty_snapshot();
        s2.capability_facts = vec![
            ordinary_carrier("W1", "op1"),
            ordinary_carrier("W2", "op2"),
            ordinary_carrier("W3", "op3"),
            ordinary_carrier("W4", "op4"),
        ];
        *std::sync::Arc::make_mut(&mut s2.typed_edges) = vec![
            call_edge("Root", "S", "cs-root"),
            trigger_edge("S", "T", "op-t1"),
            trigger_edge("S", "T", "op-t2"),
            call_edge("S", "U", "cs-su"),
            object_run_edge("S", "V", "cs-sv"),
            call_edge("T", "W1", "cs-tw1"),
            call_edge("T", "W2", "cs-tw2"),
            call_edge("U", "W3", "cs-uw3"),
            call_edge("V", "W4", "cs-vw4"),
        ];
        fixtures.push(("(2) equal JSON", s2));
        // (3) An opaque seed (length 1) beside carriers at `dmin = 3` whose
        // first hop's JSON sorts BEFORE the opaque one's.
        let mut s3 = empty_snapshot();
        s3.capability_facts = vec![ordinary_carrier("W1", "op1"), ordinary_carrier("W2", "op2")];
        *std::sync::Arc::make_mut(&mut s3.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("Root", "Z", "cs-root"),
            call_edge("A", "B", "cs-ab"),
            call_edge("A", "C", "cs-ac"),
            call_edge("B", "W1", "cs-bw"),
            call_edge("C", "W2", "cs-cw"),
        ];
        s3.coverage = vec![opaque_coverage("Z")].into();
        fixtures.push(("(3) lengths", s3));
        // (5) An opaque seed beside carriers at `dmin = 2` (A4-01).
        let mut s5 = empty_snapshot();
        s5.capability_facts = vec![ordinary_carrier("W", "opw")];
        *std::sync::Arc::make_mut(&mut s5.typed_edges) = vec![
            call_edge("Root", "A", "cs-root"),
            call_edge("Root", "B", "cs-root"),
            call_edge("Root", "Z", "cs-root"),
            call_edge("A", "W", "cs-aw"),
            call_edge("B", "W", "cs-bw"),
        ];
        s5.coverage = vec![opaque_coverage("Z")].into();
        fixtures.push(("(5) opaque beside carriers", s5));

        let f = root_insert("cs-root");
        for (name, snap) in &fixtures {
            let oracle = w4b_oracle(snap, &f);
            assert!(oracle.len() >= 3, "{name}: precondition: {oracle:?}");
            for cap in 1..=oracle.len() + 1 {
                let out = witness_of(snap, &f, cap);
                let n = oracle.len().min(cap);
                assert_eq!(w4b_keys(&out), oracle[..n], "{name} cap {cap}");
                assert_eq!(out.truncated, oracle.len() > cap, "{name} cap {cap}");
            }
        }
    }

    /// W10, the hand-stated half: equal-JSON paths of different
    /// conditionality, and a path evicted from the window then offered again.
    /// The window must answer what the old merge answers.
    #[test]
    fn w10_streaming_merge_equals_the_old_merge_on_hand_input() {
        use crate::engine::l5::conditionality::{CONDITIONAL, LOOP_BODY, UNCONDITIONAL, UNKNOWN};
        let p = |tags: &[&str]| ProjPath::from_hops(tags.iter().map(|t| mk_hop(t)).collect());
        // (path, cond, input truncated), offered one input at a time.
        let inputs: Vec<(Vec<ProjPath>, Vec<_>, bool)> = vec![
            (
                vec![p(&["d"]), p(&["c"])],
                vec![LOOP_BODY, CONDITIONAL],
                false,
            ),
            (vec![p(&["c"])], vec![UNCONDITIONAL], false),
            (
                vec![p(&["b"]), p(&["a"]), p(&["b2"])],
                vec![UNKNOWN, LOOP_BODY, CONDITIONAL],
                false,
            ),
            // `d` was evicted by `a`, `b` and `b2`; offered again, it stays out.
            (
                vec![p(&["d"]), p(&["e", "e"])],
                vec![CONDITIONAL, LOOP_BODY],
                false,
            ),
        ];
        let (mut old_paths, mut old_conds, mut old_trunc) = (Vec::new(), Vec::new(), false);
        let mut window = ViaWindow::default();
        for (paths, conds, trunc) in inputs {
            let (via, t, all, all_conds) = merge_normalize_via_paths(
                &old_paths,
                &old_conds,
                old_trunc,
                &paths,
                &conds,
                trunc,
                MAX_VIA_PATHS,
            );
            (old_paths, old_conds, old_trunc) = (all, all_conds, t);
            for (path, cond) in paths.into_iter().zip(conds) {
                window.offer(path, cond);
            }
            window.truncated |= trunc;
            let json = |v: &[Vec<QueryWitnessHop>]| {
                v.iter().map(|h| query_hops_json(h)).collect::<Vec<_>>()
            };
            assert_eq!(json(&window.printed()), json(&via));
            assert_eq!(window.truncated(), t);
            assert_eq!(
                window.conditionality(),
                crate::engine::l5::conditionality::effect_conditionality(&old_conds, t)
            );
        }
        assert!(
            old_trunc,
            "precondition: more than MAX_VIA_PATHS distinct paths"
        );
        let kept: Vec<String> = window
            .paths
            .iter()
            .map(|q| query_hops_json(&q.materialize()))
            .collect();
        let want: Vec<String> = ["a", "b", "b2", "c"]
            .iter()
            .map(|t| query_hops_json(&[mk_hop(t)]))
            .collect();
        assert_eq!(kept, want, "precondition: `d` evicted and kept out");
    }

    fn r0_corpus_models() -> Vec<Model> {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let mut dirs: Vec<_> = std::fs::read_dir(&corpus)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.join("app.json").is_file())
            .collect();
        dirs.sort();
        dirs.iter()
            .filter_map(|dir| {
                crate::program::model::program_calls::assemble_and_resolve_workspace_program(
                    &crate::program::inputs::WorkspaceInputs::read(dir, &Default::default()),
                    false,
                    crate::program::model::workspace::AssemblyNeeds::BASE,
                )
            })
            .collect()
    }

    /// W10, the corpus half: every effect of every corpus root runs the old
    /// merge beside the window (`AccumulatedEffect::shadow`, test builds
    /// only) and asserts equal printed paths, `viaPathsTruncated` and
    /// conditionality. Vacuous without effects that merge several inputs or
    /// overflow the window.
    #[test]
    fn w10_streaming_merge_equals_the_old_merge_on_the_corpus() {
        use std::sync::atomic::Ordering;
        let (checked, merged) = (
            W10_CHECKED.load(Ordering::Relaxed),
            W10_MERGED.load(Ordering::Relaxed),
        );
        for model in r0_corpus_models() {
            let _ = compute_digest_effects_with_ordering(&model);
        }
        assert!(W10_CHECKED.load(Ordering::Relaxed) - checked > 100);
        // The corpus overflows no window; this root does: A reaches the write
        // through four call sites, four shortest paths of one effect.
        let src = r#"table 50102 "W10 Tab"
{
    fields
    {
        field(1; K; Integer) { }
    }
}

codeunit 50102 "W10 Merge"
{
    procedure Root()
    begin
        A();
    end;

    procedure A()
    begin
        Writer();
        Writer();
        Writer();
        Writer();
    end;

    procedure Writer()
    var
        Rec: Record "W10 Tab";
    begin
        Rec.Insert();
    end;
}
"#;
        let model =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &[("W10.al".to_string(), src.to_string())],
                "00000000-0000-0000-0000-00000000d1a3",
            );
        let _ = compute_digest_effects_with_ordering(&model);
        assert!(W10_MERGED.load(Ordering::Relaxed) > merged);
    }

    /// ENG-345: only the pairs a root label asks for are compared across calls.
    /// This root asks for every kind of them: its commit is in another routine,
    /// after the write and the request and before the message. A kind left out
    /// of `cross_hop_pair_is_read` fails on the question; one that got past
    /// that would lose the first label or invent the last one.
    #[test]
    fn every_pair_a_root_label_asks_for_is_compared() {
        let model = crate::engine::l5::test_support::inline_model(&[
            (
                "src/Tab.al",
                "table 50100 Cust\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n    keys { key(PK; \"No.\") { } }\n}\n",
            ),
            (
                "src/Code.al",
                r#"codeunit 50100 Pairs
{
    procedure Main()
    var
        C: Record Cust;
        Client: HttpClient;
        Resp: HttpResponseMessage;
    begin
        C.Insert();
        Client.Get('https://api.example.test/orders', Resp);
        Settle();
        Message('done');
    end;

    local procedure Settle()
    begin
        Commit();
    end;
}
"#,
            ),
        ]);
        let main = &model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Main")
            .expect("Main")
            .stable_routine_id;
        let entries = compute_digest_effects_with_ordering(&model);
        let entry = entries
            .iter()
            .find(|e| &e.routine_id == main)
            .expect("Main's entry");
        let root_labels = |effect_type: &str| -> Vec<&'static str> {
            let of_type: Vec<_> = entry
                .effects
                .iter()
                .filter(|e| e.effect_type == effect_type)
                .collect();
            assert_eq!(of_type.len(), 1, "precondition: one {effect_type}");
            of_type[0]
                .scoped_guarantees
                .iter()
                .filter(|g| g.scope == "root")
                .map(|g| g.label)
                .collect()
        };
        let io = root_labels("HTTP");
        assert!(io.contains(&"EXTERNAL_IO_BEFORE_COMMIT"), "{io:?}");
        assert!(io.contains(&"WRITE_PENDING_AT_EXTERNAL_IO"), "{io:?}");
        let commit = root_labels("COMMIT");
        assert!(commit.contains(&"EXTERNAL_IO_BEFORE_COMMIT"), "{commit:?}");
        // The commit settles the write before the message.
        let ui = root_labels("UI_MESSAGE");
        assert!(!ui.contains(&"WRITE_PENDING_AT_UI"), "{ui:?}");
    }

    /// O1 (a): for every ordered pair of occurrences of every corpus root's
    /// groups, the on-demand test equals membership in `build_hb_edges`'
    /// output (the check runs inside `compute_ordering` in test builds).
    #[test]
    fn o1_on_demand_happens_before_equals_the_edge_list_on_the_corpus() {
        use std::sync::atomic::Ordering;
        let (pairs, edges) = (
            crate::engine::l5::ordering_engine::O1_PAIRS.load(Ordering::Relaxed),
            crate::engine::l5::ordering_engine::O1_EDGES.load(Ordering::Relaxed),
        );
        for model in r0_corpus_models() {
            let _ = compute_digest_effects_with_ordering(&model);
        }
        assert!(crate::engine::l5::ordering_engine::O1_PAIRS.load(Ordering::Relaxed) - pairs > 100);
        assert!(crate::engine::l5::ordering_engine::O1_EDGES.load(Ordering::Relaxed) > edges);
    }

    // -----------------------------------------------------------------------
    // #160 step 6 rule B (spec §14.3.5): boundary witnesses and grouped
    // boundary effects, on hand-stated trees. Routine ids are `<Name>#`;
    // `Dep*` routines are the dependency app `XDep`'s.
    // -----------------------------------------------------------------------

    /// A tree over `routines` (displays = the names), the tables `tables`
    /// (`x:Table:<n>` → name), rule B on with `deps` as dependency routines.
    fn rb_snapshot(routines: &[&str], deps: &[&str], tables: &[(u32, &str)]) -> CapabilitySnapshot {
        let mut snap = empty_snapshot();
        let mut ids: Vec<(String, String)> = routines
            .iter()
            .map(|r| (format!("{r}#"), r.to_string()))
            .chain(
                tables
                    .iter()
                    .map(|(n, t)| (format!("x:Table:{n}"), t.to_string())),
            )
            .collect();
        ids.sort();
        snap.identities = SnapshotIdentityTable {
            stable_ids: ids.iter().map(|p| p.0.clone()).collect(),
            display_names: ids.iter().map(|p| p.1.clone()).collect(),
        }
        .into();
        snap.boundary = Some(crate::engine::l5::snapshot::BoundaryRule {
            dependency_app: deps
                .iter()
                .map(|d| (format!("{d}#"), std::sync::Arc::from("XDep")))
                .collect(),
        });
        snap
    }

    /// A physical `op` on table `n` by `subject#`: direct with its operation
    /// `opid`, or inherited with first hop `cs`.
    fn rb_fact(subject: &str, op: &str, n: u32, opid: Option<&str>, cs: Option<&str>) -> Fact {
        let prov = if cs.is_some() { "inherited" } else { "direct" };
        let mut f = make_fact(op, "table", Some(&format!("x/table/{n}")), prov, opid, cs).fields();
        f.subject = format!("{subject}#");
        f.extra = Some(SnapCapabilityExtra::Table {
            op_subtype: None,
            record_variable_id: None,
            temp_state: Some(SnapTempState::Known { value: false }),
        });
        f.into()
    }

    fn rb_call(from: &str, to: &str, cs: &str) -> SnapshotGraphEdge {
        call_edge(&format!("{from}#"), &format!("{to}#"), cs)
    }

    /// Root `R`'s digest effects.
    fn rb_effects(snap: &CapabilitySnapshot) -> Vec<DigestEffectResult> {
        let entries = digest_query(snap, &["R#".to_string()], None, None, false);
        entries.into_iter().next().expect("R's entry").effects
    }

    fn rb_detail<'e>(e: &'e DigestEffectResult, key: &str) -> Option<&'e str> {
        e.detail
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Each printed via path as `from>to` displays, `,`-joined.
    fn rb_via(e: &DigestEffectResult) -> Vec<String> {
        e.via_paths
            .iter()
            .map(|p| {
                p.iter()
                    .map(|h| {
                        format!(
                            "{}>{}",
                            h.inner.from_display,
                            h.inner.to_display.as_deref().unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect()
    }

    /// B1 (T1's shape): R calls the dependency's `DepOuter`, whose `DepInner`
    /// modifies tables 18 and 36. One `DB_MODIFY` group at the call: boundary
    /// `XDep.DepOuter`, both resources (resource-id order), `unknown`, the
    /// empty via path (the root's own call is the boundary).
    #[test]
    fn b1_effects_behind_one_call_are_one_group_per_type() {
        let mut snap = rb_snapshot(
            &["R", "DepOuter", "DepInner"],
            &["DepOuter", "DepInner"],
            &[(18, "Customer"), (36, "Sales Header")],
        );
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            rb_call("R", "DepOuter", "cs1"),
            rb_call("DepOuter", "DepInner", "cs-oi"),
        ];
        snap.capability_facts = vec![
            rb_fact("DepInner", "modify", 18, Some("op18"), None),
            rb_fact("DepInner", "modify", 36, Some("op36"), None),
            rb_fact("R", "modify", 18, None, Some("cs1")),
            rb_fact("R", "modify", 36, None, Some("cs1")),
        ];
        let effects = rb_effects(&snap);
        assert_eq!(effects.len(), 1, "{effects:?}");
        let g = &effects[0];
        assert!(g.boundary_group);
        assert_eq!(g.effect_type, "DB_MODIFY");
        assert_eq!(
            g.detail,
            vec![
                ("boundary".to_string(), "XDep.DepOuter".to_string()),
                ("resourceCount".to_string(), "2".to_string()),
                (
                    "resources".to_string(),
                    "Customer, Sales Header".to_string()
                ),
            ]
        );
        assert_eq!(g.conditionality, crate::engine::l5::conditionality::UNKNOWN);
        assert_eq!(rb_via(g), vec![String::new()]);
        assert_eq!(g.evidence_callsite_id.as_deref(), Some("cs1"));
    }

    /// Final panel F1-O4: one boundary call site with SEVERAL dependency
    /// targets (an interface dispatch, a multi-candidate call) is one group,
    /// and it names every routine it enters, sorted: R's `cs1` reaches
    /// `DepB` (table 36) and `DepA` (table 18).
    #[test]
    fn a_multi_target_boundary_names_every_entered_routine() {
        let mut snap = rb_snapshot(
            &["R", "DepA", "DepB"],
            &["DepA", "DepB"],
            &[(18, "Customer"), (36, "Sales Header")],
        );
        *std::sync::Arc::make_mut(&mut snap.typed_edges) =
            vec![rb_call("R", "DepB", "cs1"), rb_call("R", "DepA", "cs1")];
        snap.capability_facts = vec![
            rb_fact("DepA", "modify", 18, Some("op18"), None),
            rb_fact("DepB", "modify", 36, Some("op36"), None),
            rb_fact("R", "modify", 36, None, Some("cs1")),
            rb_fact("R", "modify", 18, None, Some("cs1")),
        ];
        let effects = rb_effects(&snap);
        assert_eq!(effects.len(), 1, "{effects:?}");
        let g = &effects[0];
        assert_eq!(rb_detail(g, "boundary"), Some("XDep.DepA, XDep.DepB"));
        assert_eq!(rb_detail(g, "resources"), Some("Customer, Sales Header"));
    }

    /// B2: a primary-terminal effect beside a boundary group is unchanged: R's
    /// write through its own `P` keeps its per-resource effect.
    #[test]
    fn b2_a_primary_witness_keeps_its_per_resource_effect() {
        let mut snap = rb_snapshot(
            &["R", "P", "DepOuter"],
            &["DepOuter"],
            &[(18, "Customer"), (50, "Ws Log")],
        );
        *std::sync::Arc::make_mut(&mut snap.typed_edges) =
            vec![rb_call("R", "P", "cs0"), rb_call("R", "DepOuter", "cs1")];
        snap.capability_facts = vec![
            rb_fact("P", "modify", 50, Some("op50"), None),
            rb_fact("DepOuter", "modify", 18, Some("op18"), None),
            rb_fact("R", "modify", 50, None, Some("cs0")),
            rb_fact("R", "modify", 18, None, Some("cs1")),
        ];
        let effects = rb_effects(&snap);
        let plain: Vec<_> = effects.iter().filter(|e| !e.boundary_group).collect();
        assert_eq!(plain.len(), 1, "{effects:?}");
        assert_eq!(rb_detail(plain[0], "resourceId"), Some("x/table/50"));
        assert_eq!(rb_detail(plain[0], "boundary"), None);
        assert_eq!(rb_via(plain[0]), vec!["R>P".to_string()]);
        assert_eq!(plain[0].evidence_operation_id.as_deref(), Some("op50"));
        let groups: Vec<_> = effects.iter().filter(|e| e.boundary_group).collect();
        assert_eq!(groups.len(), 1, "{effects:?}");
        assert_eq!(rb_detail(groups[0], "resources"), Some("Customer"));
    }

    /// B3: more than 10 resources: `resourceCount` is exact and the first 10
    /// are listed, in resource-id order.
    #[test]
    fn b3_a_group_lists_its_first_ten_resources() {
        let tables: Vec<(u32, String)> = (101..=112).map(|n| (n, format!("T{n}"))).collect();
        let named: Vec<(u32, &str)> = tables.iter().map(|(n, t)| (*n, t.as_str())).collect();
        let mut snap = rb_snapshot(&["R", "DepOuter"], &["DepOuter"], &named);
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![rb_call("R", "DepOuter", "cs1")];
        // Root facts first, in reverse: the list order is the resource ids'.
        for (n, _) in tables.iter().rev() {
            snap.capability_facts
                .push(rb_fact("R", "insert", *n, None, Some("cs1")));
            snap.capability_facts.push(rb_fact(
                "DepOuter",
                "insert",
                *n,
                Some(&format!("op{n}")),
                None,
            ));
        }
        let effects = rb_effects(&snap);
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert_eq!(rb_detail(&effects[0], "resourceCount"), Some("12"));
        let want: Vec<String> = (101..=110).map(|n| format!("T{n}")).collect();
        assert_eq!(
            rb_detail(&effects[0], "resources"),
            Some(want.join(", ").as_str())
        );
    }

    /// B5: partition within ONE fact (A2-01). R's single first hop calls the
    /// primary `Helper`, which calls `DepA` at `cs1` and `DepB` at `cs2` and
    /// fires two implicit triggers into `DepT1` (`op1`) and `DepT2` (`op2`);
    /// all four carry table 18's insert, at `dmin` = 2. R's one fact has one
    /// projected prefix (`R > Helper`) and four boundaries: four groups, four
    /// fact ids, table 18 in each, four ordering occurrences.
    #[test]
    fn b5_one_fact_behind_four_boundaries_is_four_groups() {
        let deps = ["DepA", "DepB", "DepT1", "DepT2"];
        let mut snap = rb_snapshot(
            &["R", "Helper", "DepA", "DepB", "DepT1", "DepT2"],
            &deps,
            &[(18, "Customer")],
        );
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            rb_call("R", "Helper", "cs-h"),
            rb_call("Helper", "DepA", "cs1"),
            rb_call("Helper", "DepB", "cs2"),
            trigger_edge("Helper#", "DepT1#", "op1"),
            trigger_edge("Helper#", "DepT2#", "op2"),
        ];
        snap.capability_facts = deps
            .iter()
            .map(|d| rb_fact(d, "insert", 18, Some(&format!("w-{d}")), None))
            .chain([rb_fact("R", "insert", 18, None, Some("cs-h"))])
            .collect();
        let effects = rb_effects(&snap);
        let groups: Vec<(&str, Vec<String>, &str)> = effects
            .iter()
            .filter(|e| e.boundary_group)
            .map(|e| {
                (
                    rb_detail(e, "boundary").unwrap_or(""),
                    rb_via(e),
                    rb_detail(e, "resources").unwrap_or(""),
                )
            })
            .collect();
        let want: Vec<(&str, Vec<String>, &str)> =
            ["XDep.DepA", "XDep.DepB", "XDep.DepT1", "XDep.DepT2"]
                .into_iter()
                .map(|b| (b, vec!["R>Helper".to_string()], "Customer"))
                .collect();
        let mut got = groups.clone();
        got.sort();
        assert_eq!(got, want, "{effects:?}");
        assert_eq!(effects.len(), 4, "no per-resource effect: {effects:?}");
        let ids: BTreeSet<&str> = effects.iter().map(|e| e.fact_id.as_str()).collect();
        assert_eq!(ids.len(), 4, "four distinct fact ids");
    }

    /// W4b's key under rule B: (projected length, projected hop JSONs, end),
    /// the end `boundary:<identity>`, `carrier` or `opaque` (key order).
    type W4bCutKey = (usize, Vec<String>, String);

    /// W4b's brute-force oracle with the boundary flag on: every walk of
    /// length `dmin` from Root's first hop that ends at a carrier (dependency
    /// carriers included), cut at its first dependency routine, keyed and
    /// deduplicated by key, in key order.
    fn w4b_cut_oracle(snap: &CapabilitySnapshot, f: &Fact) -> Vec<W4bCutKey> {
        let idx = build_fingerprint_indexes(snap);
        let json = |e: &SnapshotGraphEdge| -> String {
            let from = edge_from(e);
            let display = idx
                .routine_display_by_id
                .get(from)
                .cloned()
                .unwrap_or_else(|| from.to_string());
            let hop = edge_to_hop(e, &idx).expect("a walked edge has a hop");
            query_hop_json(&project_hop(&hop, from, &display, &idx).expect("every hop projects"))
        };
        let identity = |e: &SnapshotGraphEdge| match e {
            SnapshotGraphEdge::ImplicitTrigger { operation_id, .. } => format!("op:{operation_id}"),
            SnapshotGraphEdge::EventDispatch { event_id, .. } => format!("ev:{event_id}"),
            _ => format!("cs:{}", edge_callsite_id(e).unwrap()),
        };
        let carrier = |r: &str| {
            idx.direct_facts_by_routine
                .get(r)
                .is_some_and(|ds| ds.iter().any(|d| is_bfs_carrier(d, f)))
        };
        let seeds: Vec<&SnapshotGraphEdge> = idx.outgoing_edges["R#"]
            .iter()
            .copied()
            .filter(|e| is_first_hop(e, f) && edge_has_hop(e))
            .collect();
        fn walks<'e>(
            idx: &FingerprintIndexes<'e>,
            prefix: &mut Vec<&'e SnapshotGraphEdge>,
            len: usize,
            out: &mut Vec<Vec<&'e SnapshotGraphEdge>>,
        ) {
            if prefix.len() == len {
                out.push(prefix.clone());
                return;
            }
            let at = edge_to(prefix.last().expect("a seed")).expect("a hop edge has a target");
            for &e in idx.outgoing_edges.get(at).into_iter().flatten() {
                if edge_has_hop(e) && edge_to(e) != Some("R#") {
                    prefix.push(e);
                    walks(idx, prefix, len, out);
                    prefix.pop();
                }
            }
        }
        let mut keys: Vec<W4bCutKey> = Vec::new();
        for len in 1..=8 {
            let mut all = Vec::new();
            for &s in &seeds {
                walks(&idx, &mut vec![s], len, &mut all);
            }
            let found: Vec<_> = all
                .into_iter()
                .filter(|w| carrier(edge_to(w.last().unwrap()).unwrap()))
                .collect();
            if found.is_empty() {
                continue;
            }
            for w in found {
                let cut = w
                    .iter()
                    .position(|e| idx.is_dependency(edge_to(e).unwrap()));
                let n = cut.unwrap_or(w.len());
                // Every hop projects: the prefix's projected length is its depth.
                let hops: Vec<String> = w[..n].iter().map(|e| json(e)).collect();
                let end = match cut {
                    Some(i) => format!("boundary:{}", identity(w[i])),
                    None => "carrier".to_string(),
                };
                keys.push((n, hops, end));
            }
            break;
        }
        keys.sort();
        keys.dedup();
        keys
    }

    /// The witness's rule-B keys, in its order.
    fn w4b_cut_keys(o: &WitnessOutcomeExt) -> Vec<W4bCutKey> {
        let projected = o.projected.as_ref().expect("a case-C witness");
        o.paths
            .iter()
            .zip(projected)
            .enumerate()
            .map(|(i, (p, q))| {
                let end = match o.ends.get(i).cloned().flatten() {
                    Some(b) => format!("boundary:{}", b.id),
                    None if matches!(
                        p.hops.last().map(|h| &**h),
                        Some(WitnessHop::Terminal { .. })
                    ) =>
                    {
                        "carrier".to_string()
                    }
                    None => "opaque".to_string(),
                };
                (
                    q.0.len(),
                    q.0.iter().map(|h| h.json().to_string()).collect(),
                    end,
                )
            })
            .collect()
    }

    /// W4b's rule-B fixtures (spec §14.3.1 item 4, A3-01): at every cap the
    /// witness is exactly the cut oracle's first `cap` keys in order,
    /// truncated iff the oracle has more. (3) boundary candidates at depths 1,
    /// 2 and 3 plus a carrier at `dmin` = 4 (length classes ascending); (4) a
    /// shared primary prefix `R > Helper` ending at two boundaries (`cs1`,
    /// `cs2`), and two full paths through `DepA` that collapse into one
    /// (prefix, boundary) candidate.
    #[test]
    fn w4b_rule_b_cut_keys_equal_the_brute_force_order() {
        let mut fixtures: Vec<(&str, CapabilitySnapshot, usize)> = Vec::new();
        let mut s3 = rb_snapshot(
            &[
                "R", "A", "B", "C", "W", "DepD1", "DepX", "DepW1", "DepD2", "DepW2", "DepD3",
            ],
            &["DepD1", "DepX", "DepW1", "DepD2", "DepW2", "DepD3"],
            &[(18, "Customer")],
        );
        *std::sync::Arc::make_mut(&mut s3.typed_edges) = vec![
            rb_call("R", "A", "cs-root"),
            rb_call("A", "DepD1", "cs-ad1"),
            rb_call("DepD1", "DepX", "cs-d1x"),
            rb_call("DepX", "DepW1", "cs-xw1"),
            rb_call("A", "B", "cs-ab"),
            rb_call("B", "DepD2", "cs-bd2"),
            rb_call("DepD2", "DepW2", "cs-d2w2"),
            rb_call("B", "C", "cs-bc"),
            rb_call("C", "DepD3", "cs-cd3"),
            rb_call("C", "W", "cs-cw"),
        ];
        s3.capability_facts = ["DepW1", "DepW2", "DepD3", "W"]
            .iter()
            .map(|c| rb_fact(c, "insert", 18, Some(&format!("w-{c}")), None))
            .collect();
        fixtures.push(("(3) boundary lengths", s3, 4));
        let mut s4 = rb_snapshot(
            &[
                "R", "Helper", "DepA", "DepX1", "DepX2", "DepC", "DepB", "DepY", "DepC2",
            ],
            &["DepA", "DepX1", "DepX2", "DepC", "DepB", "DepY", "DepC2"],
            &[(18, "Customer")],
        );
        *std::sync::Arc::make_mut(&mut s4.typed_edges) = vec![
            rb_call("R", "Helper", "cs-root"),
            rb_call("Helper", "DepA", "cs1"),
            rb_call("Helper", "DepB", "cs2"),
            rb_call("DepA", "DepX1", "cs-ax1"),
            rb_call("DepA", "DepX2", "cs-ax2"),
            rb_call("DepX1", "DepC", "cs-x1c"),
            rb_call("DepX2", "DepC", "cs-x2c"),
            rb_call("DepB", "DepY", "cs-by"),
            rb_call("DepY", "DepC2", "cs-yc2"),
        ];
        s4.capability_facts = ["DepC", "DepC2"]
            .iter()
            .map(|c| rb_fact(c, "insert", 18, Some(&format!("w-{c}")), None))
            .collect();
        fixtures.push(("(4) shared prefix", s4, 2));

        let f = rb_fact("R", "insert", 18, None, Some("cs-root"));
        for (name, snap, n) in &fixtures {
            let oracle = w4b_cut_oracle(snap, &f);
            assert_eq!(oracle.len(), *n, "{name}: precondition: {oracle:?}");
            let idx = build_fingerprint_indexes(snap);
            for cap in 1..=oracle.len() + 1 {
                let out = reconstruct_witness_paths(
                    "R#",
                    &f,
                    &idx,
                    cap,
                    &mut HopCache::default(),
                    &mut DagCache::default(),
                    &CarrierCache::default(),
                );
                let k = oracle.len().min(cap);
                assert_eq!(w4b_cut_keys(&out), oracle[..k], "{name} cap {cap}");
                assert_eq!(out.truncated, oracle.len() > cap, "{name} cap {cap}");
            }
        }
    }

    /// Spec §14.3.1 item 4 (c) and §14.3.5 item 5 (final panel F1-S1): the
    /// proofs' cap counts DISTINCT candidates after the rule-B cut, in key
    /// order. Hand-stated precondition: a producer-only fact (no BFS carrier,
    /// so only proofs witness it). `R → P` is the first hop; `P` calls `DepA`
    /// (`cs-a`), whose two seeds give two raw proofs of length 3 that cut to
    /// ONE candidate; `P` calls `DepC` (`cs-c`), whose seed lies 4 edges deep
    /// (raw length 5, projected length 1); `P → Q → DepB` (`cs-b`) gives a
    /// length-2 candidate at raw length 4. Key order: A, C (length 1), B.
    #[test]
    fn proof_cap_counts_distinct_candidates_after_the_boundary_cut() {
        let mut snap = rb_snapshot(
            &[
                "R", "P", "Q", "DepA", "DepB", "DepC", "X", "Y", "H1", "H2", "H3", "H4",
            ],
            &["DepA", "DepB", "DepC", "X", "Y", "H1", "H2", "H3", "H4"],
            &[],
        );
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![
            rb_call("R", "P", "cs-root"),
            rb_call("P", "DepA", "cs-a"),
            rb_call("P", "DepC", "cs-c"),
            rb_call("P", "Q", "cs-q"),
            rb_call("DepA", "H1", "cs-h1"),
            rb_call("DepA", "H2", "cs-h2"),
            rb_call("DepC", "X", "cs-x"),
            rb_call("X", "Y", "cs-y"),
            rb_call("Y", "H4", "cs-h4"),
            rb_call("Q", "DepB", "cs-b"),
            rb_call("DepB", "H3", "cs-h3"),
        ];
        snap.capability_facts = vec![insert_fact(
            "H1#",
            "direct",
            Some("op-h1"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        let arena = &mut snap.pd_solution;
        let real = TempStateKind::Known(false);
        let pd = TempStateKind::ParameterDependent(0);
        arena.states = vec![
            state("H1#", pd.clone(), true, 0..0),
            state("H2#", pd.clone(), true, 0..0),
            state("H3#", pd.clone(), true, 0..0),
            state("H4#", pd, true, 0..0),
            state("Y#", real.clone(), false, 0..1),
            state("X#", real.clone(), false, 1..2),
            state("DepC#", real.clone(), false, 2..3),
            state("DepA#", real.clone(), false, 3..5),
            state("DepB#", real.clone(), false, 5..6),
            state("Q#", real.clone(), false, 6..7),
            state("P#", real.clone(), false, 7..10),
            state("R#", real, false, 10..11),
        ];
        arena.links = vec![
            (3, 8),
            (4, 7),
            (5, 6),
            (0, 4),
            (1, 5),
            (2, 10),
            (8, 9),
            (7, 1),
            (6, 2),
            (9, 3),
            (10, 0),
        ];
        arena.by_routine.insert("R#".into(), vec![11]);
        let f = insert_fact(
            "R#",
            "inherited",
            None,
            Some("cs-root"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let ends = |cap: usize| -> (Vec<String>, bool) {
            let out = reconstruct_witness_paths(
                "R#",
                &f,
                &idx,
                cap,
                &mut HopCache::default(),
                &mut DagCache::default(),
                &CarrierCache::default(),
            );
            let keys = w4b_cut_keys(&out)
                .into_iter()
                .map(|(len, _, end)| format!("{len} {end}"))
                .collect();
            (keys, out.truncated)
        };
        let all = [
            "1 boundary:cs:cs-a",
            "1 boundary:cs:cs-c",
            "2 boundary:cs:cs-b",
        ];
        assert_eq!(ends(HARD_PATH_CAP), (all.map(String::from).to_vec(), false));
        for cap in 1..=all.len() + 1 {
            let k = all.len().min(cap);
            assert_eq!(
                ends(cap),
                (
                    all[..k].iter().map(|s| s.to_string()).collect(),
                    all.len() > cap
                ),
                "cap {cap}"
            );
        }
    }

    /// Perf guard (#289): the proof walk tests a crossed partial path's key by
    /// its id, never by hashing the key. Hand-stated precondition, the CDO
    /// shape: one boundary's key is FOUND early (the boundary into DepA,
    /// `cs-P-DepA`, seed `H1` at depth 1), and another boundary (into DepW,
    /// `cs-P-DepW`) opens a dependency lattice of 6 layers × 3 routines, fully
    /// linked, with no seed: 3 + 9 + … + 729 = 1092 crossed partial paths, each
    /// popped while `found` is non-empty. DepA's dead branch `X1 → X2` is
    /// dropped once its key is found.
    /// Limits: it pins per-pop key hashing and the drop-at-pop on this fixture,
    /// not enumeration work in general (an extra-pop regression shows only as
    /// `popped`, and only here). It counts only `ProofKey`'s `Hash`; the
    /// `proof_key` module keeps the key's fields private, so the walk cannot
    /// key `found` on the raw `Vec<u32>` (ENG-100: each hop's JSON as an id; the
    /// texts are read once per edge, `HOP_TEXTS_INTERNED`). Still uncounted: comparing keys
    /// with `==` per pop (a linear scan), or keying `found` on another value
    /// built per pop (the edge list, a string made from the hops).
    #[test]
    fn proof_walk_hashes_keys_per_crossing_not_per_partial_path() {
        let mut names: Vec<String> = ["R", "P", "DepA", "H1", "X1", "X2", "DepW"]
            .map(String::from)
            .to_vec();
        for l in 1..=6 {
            for j in 0..3 {
                names.push(format!("W{l}{j}"));
            }
        }
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut snap = rb_snapshot(&refs, &refs[2..], &[]);
        let mut edges = Vec::new();
        let mut edge = |from: &str, to: &str| {
            edges.push(rb_call(from, to, &format!("cs-{from}-{to}")));
            edges.len() - 1
        };
        let e_root = edge("R", "P");
        let e_a = edge("P", "DepA");
        let e_w = edge("P", "DepW");
        let e_h1 = edge("DepA", "H1");
        let e_x1 = edge("DepA", "X1");
        let e_x2 = edge("X1", "X2");
        // Arena, bottom-up: (routine, seed, links as (callee state, edge)).
        type Row = (String, bool, Vec<(usize, usize)>);
        let real = TempStateKind::Known(false);
        let mut rows: Vec<Row> = vec![
            ("H1#".into(), true, vec![]),
            ("X2#".into(), false, vec![]),
            ("X1#".into(), false, vec![(1, e_x2)]),
            ("DepA#".into(), false, vec![(0, e_h1), (2, e_x1)]),
        ];
        let mut below: Vec<usize> = Vec::new();
        for l in (1..=6).rev() {
            let mut layer = Vec::new();
            for j in 0..3 {
                let from = format!("W{l}{j}");
                let links = below
                    .iter()
                    .enumerate()
                    .map(|(k, &s)| (s, edge(&from, &format!("W{}{k}", l + 1))))
                    .collect();
                rows.push((format!("{from}#"), false, links));
                layer.push(rows.len() - 1);
            }
            below = layer;
        }
        let links = below
            .iter()
            .enumerate()
            .map(|(k, &s)| (s, edge("DepW", &format!("W1{k}"))))
            .collect();
        rows.push(("DepW#".into(), false, links));
        let dep_w = rows.len() - 1;
        rows.push(("P#".into(), false, vec![(3, e_a), (dep_w, e_w)]));
        rows.push(("R#".into(), false, vec![(rows.len() - 1, e_root)]));
        snap.typed_edges = edges.into();
        snap.capability_facts = vec![insert_fact(
            "H1#",
            "direct",
            Some("op-h1"),
            None,
            SnapTempState::ParameterDependent { parameter_index: 0 },
        )];
        let arena = &mut snap.pd_solution;
        for (routine, seed, links) in rows {
            let start = arena.links.len();
            arena.links.extend(links);
            let temp = if seed {
                TempStateKind::ParameterDependent(0)
            } else {
                real.clone()
            };
            arena
                .states
                .push(state(&routine, temp, seed, start..arena.links.len()));
        }
        let root_state = arena.states.len() - 1;
        arena.by_routine.insert("R#".into(), vec![root_state]);
        let f = insert_fact(
            "R#",
            "inherited",
            None,
            Some("cs-R-P"),
            SnapTempState::Known { value: false },
        );
        let idx = build_fingerprint_indexes(&snap);
        let before = PROOF_KEY_HASHES.with(|n| n.get());
        let texts_before = HOP_TEXTS_INTERNED.with(|n| n.get());
        let out = enumerate_proofs("R#", &f, &idx, HARD_PATH_CAP, &mut HopCache::default());
        let hashes = PROOF_KEY_HASHES.with(|n| n.get()) - before;
        let texts = HOP_TEXTS_INTERNED.with(|n| n.get()) - texts_before;
        // ENG-100: a key holds ids, and each hop's text is read once per edge. A
        // crossing key is the path BEFORE the crossing edge (`key_of(.., ni, ..)`),
        // so both crossing keys are `[e_root]` (with different boundaries): 1 text
        // read, not 2 (review, sol). DISCRIMINATION (2026-11-16): `json_id` without
        // its per-edge cell (the text looked up on every call) -> 2.
        assert_eq!(texts, 1, "hop texts read");
        assert_eq!(out.paths, vec![(vec![e_root, e_a, e_h1], 0)]);
        assert!(!out.truncated && !out.incomplete, "{:?}", out.diagnostics);
        // R and P, then one state search per crossing (#369): DepA and H1
        // (the nearest seed; X1 is never visited), DepW and its 18 lattice
        // states, each once — not its 1092 partial paths.
        assert_eq!(out.popped, 2 + 2 + (1 + 18));
        // Two crossings (cs-P-DepA, cs-P-DepW), each key hashed once on insert;
        // the seed reuses its crossed id. Design fallback F3 allows loosening
        // this only to `2 * (crossings + seeds)`, never to a per-pop number.
        assert_eq!(hashes, 2, "{hashes} key hashes for {} pops", out.popped);
    }

    /// #369: an own row with no witness has no terminal id, so its fact id
    /// is keyed by its first originating operation and its table. Hand-stated
    /// precondition: three inherited modifies at `R`, first hop `cs1` into
    /// `M`, with no carrier anywhere (no direct fact), so each witness is
    /// empty; two share operation `opA` (a RecordRef writing two tables), the
    /// third is `opB`. Before, all three rows had one key, `R||callsite||…`.
    #[test]
    fn no_path_rows_have_distinct_fact_ids() {
        let mut snap = rb_snapshot(&["R", "M"], &[], &[(18, "Customer"), (36, "Sales Header")]);
        *std::sync::Arc::make_mut(&mut snap.typed_edges) = vec![rb_call("R", "M", "cs1")];
        snap.capability_facts = vec![
            rb_fact("R", "modify", 18, Some("opA"), Some("cs1")),
            rb_fact("R", "modify", 36, Some("opA"), Some("cs1")),
            rb_fact("R", "modify", 37, Some("opB"), Some("cs1")),
        ];
        let effects = rb_effects(&snap);
        assert_eq!(effects.len(), 3, "{effects:?}");
        assert!(
            effects.iter().all(|e| !e.boundary_group
                && e.via_paths.is_empty()
                && e.evidence.source_kind == "unavailable"),
            "precondition: three no-path rows: {effects:?}"
        );
        let ids: BTreeSet<&str> = effects.iter().map(|e| e.fact_id.as_str()).collect();
        assert_eq!(ids.len(), 3, "{effects:?}");
        let keys: BTreeSet<&str> = effects.iter().map(|e| e.canonical_key.as_str()).collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "R#||operation|opA|DB_MODIFY|x/table/18",
                "R#||operation|opA|DB_MODIFY|x/table/36",
                "R#||operation|opB|DB_MODIFY|x/table/37",
            ])
        );
    }
}

// MCP output wave 2, W2-0a: the read-side indexes on adversarial workspaces.
#[cfg(test)]
#[path = "wave2_index_tests.rs"]
pub(crate) mod wave2_index_tests;

// #369: own rows with no witness path, and their fact ids.
#[cfg(test)]
#[path = "no_path_tests.rs"]
mod no_path_tests;
