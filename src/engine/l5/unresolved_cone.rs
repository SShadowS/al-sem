//! Port of al-sem `src/digest/unresolved-cone.ts`.
//!
//! BFS over the snapshot's typed-edge graph from a root routine, collecting
//! every callsite-resolution ledger row whose status is NOT "resolved" or
//! "builtin" (open-world honesty: "polymorphic" is always included).
//!
//! The BFS is DETERMINISTIC: the expansion queue is sorted by target routineId
//! at each step (matching the TS sort). Items are deduped by callsiteId string
//! and sorted by (owningRoutine, anchorFile, anchorLine, calleeDisplay,
//! anchorColumn, candidates, callsiteId). The order is total: callsiteId is
//! unique per item, so the hash-map collection order never reaches the output.
//!
//! Default caps (must match witness BFS):
//!   maxDepth   = 64
//!   maxVisited = 25_000

use std::collections::{HashMap, HashSet, VecDeque};

use crate::engine::l5::snapshot::{CapabilitySnapshot, SnapshotGraphEdge};
use crate::fxhash::{FxHashMap, FxHashSet};

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct UnresolvedConeItem {
    /// The ledger row's callsite id: the dedupe key and the last sort tie-break.
    pub callsite_id: String,
    /// Workspace-relative forward-slash anchor (may be absent).
    pub callsite_file: Option<String>,
    pub callsite_line: Option<u32>,
    pub callsite_column: Option<u32>,
    pub callee_display: String,
    pub status: String,
    pub candidates: Option<Vec<String>>,
    pub open_world: Option<bool>,
    /// G24: every implementer of this interface site is in the model, so a
    /// closed world (no implementer beyond the loaded ones) follows it all:
    /// at least one candidate, no to-less route (a dependency implementer
    /// whose body is not loaded: in `resolved_edges`, never in `candidates`)
    /// and no `unresolvedCandidates`. Not serialized.
    pub closed_world_followable: bool,
    /// G29: the call stack's publishers select this interface site's
    /// implementations (`SnapshotCallsiteResolution::publisher_scoped`). Not
    /// serialized.
    pub publisher_scoped: bool,
    /// ENG-762: the root reaches this site only through a configured dispatch. Not serialized;
    /// prove names the dispatch as a blocker.
    pub arm_only: bool,
    pub owning_routine: String,
    pub owning_routine_display: String,
}

#[derive(Debug, Clone)]
pub struct UnresolvedTraversal {
    pub truncated: bool,
    pub max_depth: u32,
    pub visited_routines: usize,
    /// Of the visited routines, those of a dependency app (the tree's
    /// boundary rule), the root excluded: whether the cone reaches
    /// dependency code at all, effects or not (round-2 n07). 0 when the tree
    /// carries no boundary (single-app).
    pub dependency_routines: usize,
}

pub struct UnresolvedConeResult {
    pub items: Vec<UnresolvedConeItem>,
    pub traversal: UnresolvedTraversal,
    /// All visited routine stable IDs (for gapsInCone computation).
    pub visited_ids: HashSet<String>,
}

pub(crate) const DEFAULT_MAX_DEPTH: u32 = 64;
pub(crate) const DEFAULT_MAX_VISITED: usize = 25_000;

// ---------------------------------------------------------------------------
// unresolvedCone
// ---------------------------------------------------------------------------

/// Normalize a source file path for the callsite anchor.
/// Mirrors TS `normalizeAnchorPath(ce.sourceFile, workspaceRoot)` where
/// workspaceRoot is the empty string (no filesystem prefix to strip) — so
/// this is just backslash normalization. The `ws:` / `app:` scheme prefixes
/// are PRESERVED (the caller passed no workspace root to strip against).
fn normalize_anchor_path(p: &str) -> String {
    p.replace('\\', "/")
}

/// Whether a ledger row is an unresolved cone item: not "resolved" or
/// "builtin" (open-world rule), and not a closed interface site (#264: a
/// known candidate set, not an unresolved call).
pub(crate) fn is_listed(row: &crate::engine::l5::snapshot::SnapshotCallsiteResolution) -> bool {
    is_listed_parts(
        &row.status,
        row.open_world,
        row.unresolved_candidates.as_ref().is_none_or(Vec::is_empty),
    )
}

/// [`is_listed`] over a row's three fields, for a reader that holds the row
/// as a deserialized snapshot (`diff`'s raise view, ENG-253).
pub(crate) fn is_listed_parts(
    status: &str,
    open_world: Option<bool>,
    no_unresolved_candidates: bool,
) -> bool {
    if status == "resolved" || status == "builtin" {
        return false;
    }
    !(status == "polymorphic" && open_world == Some(false) && no_unresolved_candidates)
}

#[cfg(test)]
#[path = "unresolved_cone_legacy.rs"]
mod legacy;
#[cfg(test)]
pub(crate) use legacy::unresolved_cone_legacy;

#[cfg(test)]
thread_local! {
    /// [`ConeIndexes::new`] calls on this thread (TLS-17's "built once per
    /// read" test; thread-local, so tests running in parallel do not share it).
    pub(crate) static INDEX_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The five indexes [`unresolved_cone_in`] reads, over the whole snapshot
/// (TLS-17). They depend only on `snap`, so one read builds them once and
/// looks them up for every root (`digest_cli`'s `FinishCx`); the search
/// only looks them up by key, and `&ConeIndexes` lets nothing change them.
pub(crate) struct ConeIndexes<'s> {
    display_by_id: HashMap<&'s str, &'s str>,
    callsite_by_id: HashMap<&'s str, &'s crate::engine::l5::snapshot::SnapshotCallsiteEvidence>,
    outgoing: FxHashMap<&'s str, Vec<&'s str>>,
    /// ENG-762: the targets by code of each routine with a configured edge (a dispatcher).
    code_outgoing: FxHashMap<&'s str, Vec<&'s str>>,
    ledger_by_routine:
        HashMap<&'s str, Vec<&'s crate::engine::l5::snapshot::SnapshotCallsiteResolution>>,
}

/// The cone of `root` with the default limits, building the indexes for this
/// one root ([`unresolved_cone_in`] reads them built once).
pub fn unresolved_cone(snap: &CapabilitySnapshot, root: &str) -> UnresolvedConeResult {
    unresolved_cone_in(
        snap,
        &ConeIndexes::new(snap),
        root,
        DEFAULT_MAX_DEPTH,
        DEFAULT_MAX_VISITED,
    )
}

impl<'s> ConeIndexes<'s> {
    pub(crate) fn new(snap: &'s CapabilitySnapshot) -> ConeIndexes<'s> {
        #[cfg(test)]
        INDEX_BUILDS.with(|n| n.set(n.get() + 1));

        // --- displayById (identities table) ---
        let mut display_by_id: HashMap<&str, &str> = HashMap::new();
        for i in 0..snap.identities.stable_ids.len() {
            let id = snap
                .identities
                .stable_ids
                .get(i)
                .map(|s| s.as_str())
                .unwrap_or("");
            let name = snap
                .identities
                .display_names
                .get(i)
                .map(|s| s.as_str())
                .unwrap_or("");
            if !id.is_empty() {
                display_by_id.insert(id, name);
            }
        }

        // --- callsiteById (callsiteIndex) ---
        let mut callsite_by_id: HashMap<
            &str,
            &crate::engine::l5::snapshot::SnapshotCallsiteEvidence,
        > = HashMap::new();
        for cs in &snap.callsite_index {
            callsite_by_id.insert(cs.callsite_id.as_str(), cs);
        }

        // --- outgoing edges (typed-edge → to) for BFS expansion ---
        // Only edges that have a `to` (i.e. all except object-run-unresolved).
        let mut outgoing: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
        for edge in snap.typed_edges.iter() {
            let from = edge_from(edge);
            let to = edge_to(edge);
            if let Some(to) = to {
                outgoing.entry(from).or_default().push(to);
            }
        }
        // Sort each bucket for determinism.
        for bucket in outgoing.values_mut() {
            bucket.sort_unstable();
        }
        let mut code_outgoing: FxHashMap<&str, Vec<&str>> = snap
            .configured
            .edges
            .iter()
            .map(|&i| (edge_from(&snap.typed_edges[i]), Vec::new()))
            .collect();
        if !code_outgoing.is_empty() {
            for (i, edge) in snap.typed_edges.iter().enumerate() {
                if let Some(to) = edge_to(edge)
                    && !snap.configured.edges.contains(&i)
                    && let Some(out) = code_outgoing.get_mut(edge_from(edge))
                {
                    out.push(to);
                }
            }
        }

        // --- ledger by routine ---
        let mut ledger_by_routine: HashMap<
            &str,
            Vec<&crate::engine::l5::snapshot::SnapshotCallsiteResolution>,
        > = HashMap::new();
        for row in snap.callsite_resolutions.iter() {
            ledger_by_routine
                .entry(row.from.as_str())
                .or_default()
                .push(row);
        }

        ConeIndexes {
            display_by_id,
            callsite_by_id,
            outgoing,
            code_outgoing,
            ledger_by_routine,
        }
    }

    /// ENG-762: what `root` reaches by code, of `reached` (its whole cone); `None` when no
    /// configured dispatch is in it, so all of it is code.
    /// (A routine outside `reached` may be in the answer; no code route goes on from one.)
    fn by_code<'i>(
        &'i self,
        root: &'i str,
        reached: &HashSet<String>,
    ) -> Option<FxHashSet<&'i str>> {
        if !self.code_outgoing.keys().any(|d| reached.contains(*d)) {
            return None;
        }
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        seen.insert(root);
        let mut stack = vec![root];
        while let Some(r) = stack.pop() {
            let out = self.code_outgoing.get(r).or_else(|| self.outgoing.get(r));
            for &to in out.into_iter().flatten() {
                if seen.insert(to) && reached.contains(to) {
                    stack.push(to);
                }
            }
        }
        Some(seen)
    }
}

/// The unresolved cone of `root` over `snap`, reading `idx` (built from the
/// same `snap`), within `max_depth` hops and `max_visited` routines (the
/// production limits are [`DEFAULT_MAX_DEPTH`] and `DEFAULT_MAX_VISITED`; a
/// test passes smaller ones).
pub(crate) fn unresolved_cone_in(
    snap: &CapabilitySnapshot,
    idx: &ConeIndexes<'_>,
    root: &str,
    max_depth: u32,
    max_visited: usize,
) -> UnresolvedConeResult {
    let ConeIndexes {
        display_by_id,
        callsite_by_id,
        outgoing,
        code_outgoing: _,
        ledger_by_routine,
    } = idx;

    // --- BFS ---
    let mut collected: HashSet<String> = HashSet::new(); // routine ids whose ledger was harvested
    let mut visited: HashSet<String> = HashSet::new();
    let mut truncated = false;

    // items deduped by callsiteId
    let mut items_by_csid: HashMap<String, UnresolvedConeItem> = HashMap::new();

    // Queue: (routineId, depth)
    let mut queue: VecDeque<(String, u32)> = VecDeque::new();
    visited.insert(root.to_string());
    queue.push_back((root.to_string(), 0));

    while let Some((routine, depth)) = queue.pop_front() {
        // Harvest ledger rows
        if !collected.contains(&routine) {
            collected.insert(routine.clone());
            let rows = ledger_by_routine
                .get(routine.as_str())
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            for row in rows {
                if !is_listed(row) {
                    continue;
                }
                let cs_key = row.callsite_id.clone();
                if items_by_csid.contains_key(&cs_key) {
                    continue; // dedupe
                }

                // Join callsiteIndex for anchor
                let cs_ev = callsite_by_id.get(row.callsite_id.as_str()).copied();
                let (callsite_file, callsite_line, callsite_column) = match cs_ev {
                    Some(ev) => (
                        Some(normalize_anchor_path(&ev.source_file)),
                        Some(ev.start_line),
                        Some(ev.start_column),
                    ),
                    None => (None, None, None),
                };

                let candidates = if row
                    .candidates
                    .as_ref()
                    .map(|v| !v.is_empty())
                    .unwrap_or(false)
                {
                    row.candidates.clone()
                } else {
                    None
                };

                let open_world = if row.open_world == Some(true) {
                    Some(true)
                } else {
                    None
                };

                items_by_csid.insert(
                    cs_key.clone(),
                    UnresolvedConeItem {
                        callsite_id: cs_key,
                        callsite_file,
                        callsite_line,
                        callsite_column,
                        callee_display: row.callee_display.clone(),
                        status: row.status.clone(),
                        candidates,
                        open_world,
                        closed_world_followable: row
                            .candidates
                            .as_ref()
                            .is_some_and(|c| !c.is_empty() && c.len() == row.resolved_edges.len())
                            && row.unresolved_candidates.as_ref().is_none_or(Vec::is_empty),
                        publisher_scoped: row.publisher_scoped,
                        // A site in an arm itself; what an arm calls is marked below.
                        arm_only: snap.configured.call_sites.contains(&row.callsite_id),
                        owning_routine: routine.clone(),
                        owning_routine_display: display_by_id
                            .get(routine.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| routine.clone()),
                    },
                );
            }
        }

        // Don't expand if at maxDepth
        if depth >= max_depth {
            let out = outgoing
                .get(routine.as_str())
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            if out.iter().any(|to| !visited.contains(*to)) {
                truncated = true;
            }
            continue;
        }

        // Expand: enqueue unvisited neighbors (sorted for determinism)
        let out = outgoing
            .get(routine.as_str())
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        for &to in out {
            if visited.contains(to) {
                continue;
            }
            if visited.len() >= max_visited {
                truncated = true;
                break;
            }
            visited.insert(to.to_string());
            queue.push_back((to.to_string(), depth + 1));
        }
    }

    let mut all_items: Vec<UnresolvedConeItem> = items_by_csid.into_values().collect();
    all_items.sort_by(item_order);
    if !all_items.is_empty()
        && let Some(code) = idx.by_code(root, &visited)
    {
        for item in &mut all_items {
            item.arm_only |= !code.contains(item.owning_routine.as_str());
        }
    }
    let dependency_routines = snap.boundary.as_ref().map_or(0, |b| {
        visited
            .iter()
            .filter(|v| v.as_str() != root && b.dependency_app.contains_key(v.as_str()))
            .count()
    });

    UnresolvedConeResult {
        items: all_items,
        traversal: UnresolvedTraversal {
            truncated,
            max_depth,
            visited_routines: visited.len(),
            dependency_routines,
        },
        visited_ids: visited,
    }
}

/// The items' total order (see the module doc). The items come out of a hash
/// map, so any tie left here would surface its iteration order in the output.
fn item_order(a: &UnresolvedConeItem, b: &UnresolvedConeItem) -> std::cmp::Ordering {
    a.owning_routine
        .cmp(&b.owning_routine)
        .then_with(|| {
            let af = a.callsite_file.as_deref().unwrap_or("");
            af.cmp(b.callsite_file.as_deref().unwrap_or(""))
        })
        .then_with(|| {
            a.callsite_line
                .unwrap_or(0)
                .cmp(&b.callsite_line.unwrap_or(0))
        })
        .then_with(|| a.callee_display.cmp(&b.callee_display))
        // The tie-breaks of the old key (routine, file, line, callee).
        .then_with(|| {
            a.callsite_column
                .unwrap_or(0)
                .cmp(&b.callsite_column.unwrap_or(0))
        })
        .then_with(|| a.candidates.cmp(&b.candidates))
        .then_with(|| a.callsite_id.cmp(&b.callsite_id))
}

/// Place the items the snapshot holds no call-site evidence for (engine
/// limits B8). The snapshot's `callsite_index` keeps only the sites a fact
/// or a typed edge names, so a call with no target at all (an interface
/// call no loaded object implements) has a ledger row but no evidence, and
/// its item came out with no anchor: the rollup counted it `not placed`
/// while explain, which falls back to the model's call site, listed it
/// under `gaps in workspace code`. `site_of(owning routine, call site id)`
/// is that model call site's anchor (`file`, line, column); every reader of
/// the cone (explain, digest, prove, query) then places the item alike. The
/// items are sorted again, as their order reads the anchor.
pub(crate) fn place_items(
    items: &mut [UnresolvedConeItem],
    site_of: impl Fn(&str, &str) -> Option<(String, u32, u32)>,
) {
    let mut placed = false;
    for it in items.iter_mut().filter(|i| i.callsite_file.is_none()) {
        if let Some((file, line, column)) = site_of(&it.owning_routine, &it.callsite_id) {
            it.callsite_file = Some(normalize_anchor_path(&file));
            it.callsite_line = Some(line);
            it.callsite_column = Some(column);
            placed = true;
        }
    }
    if placed {
        items.sort_by(item_order);
    }
}

// ---------------------------------------------------------------------------
// Edge accessors (the snapshot's public ones)
// ---------------------------------------------------------------------------

fn edge_from(e: &SnapshotGraphEdge) -> &str {
    e.edge_from()
}

fn edge_to(e: &SnapshotGraphEdge) -> Option<&str> {
    e.edge_to()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::snapshot::{
        CapabilitySnapshot, SnapshotCallsiteEvidence, SnapshotCallsiteResolution,
        SnapshotIdentityTable, SnapshotRange, SnapshotSourceAnchor,
    };

    fn empty_snap() -> CapabilitySnapshot {
        CapabilitySnapshot {
            identities: SnapshotIdentityTable {
                stable_ids: Vec::new(),
                display_names: Vec::new(),
            }
            .into(),
            capability_facts: Vec::new(),
            typed_edges: Default::default(),
            operation_index: Vec::new(),
            callsite_index: Vec::new(),
            callsite_resolutions: Default::default(),
            analysis_gaps: Default::default(),
            coverage: Vec::new().into(),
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

    fn cs_ev(id: &str, routine: &str, file: &str, line: u32) -> SnapshotCallsiteEvidence {
        SnapshotCallsiteEvidence {
            callsite_id: id.into(),
            routine: routine.into(),
            source_file: file.into(),
            start_line: line,
            start_column: 4,
            end_line: line,
            end_column: 20,
            callee_display: "Callee".into(),
            control_context: None,
            order: None,
            under_asserterror: None,
        }
    }

    fn resolution(
        cs_id: &str,
        from: &str,
        callee: &str,
        status: &str,
        candidates: Option<Vec<String>>,
        open_world: Option<bool>,
    ) -> SnapshotCallsiteResolution {
        SnapshotCallsiteResolution {
            callsite_id: cs_id.into(),
            from: from.into(),
            callee_display: callee.into(),
            dispatch_kind: "interface".into(),
            status: status.into(),
            resolved_edges: Vec::new(),
            candidates,
            open_world,
            unresolved_candidates: None,
            result_consumed: None,
            under_asserterror: None,
            publisher_scoped: false,
            build_chooses: false,
        }
    }

    #[test]
    fn polymorphic_row_with_candidates_and_open_world_included() {
        // ORACLE: a polymorphic (interface-dispatch) ledger row is INCLUDED in the
        // cone even though "polymorphic" is a distinct (non-resolved) status, and it
        // carries candidates[] + openWorld:true. 0 corpus coverage.
        let mut snap = empty_snap();
        let ids = std::sync::Arc::make_mut(&mut snap.identities);
        ids.stable_ids.push("app:Codeunit:1#root".into());
        ids.display_names.push("Codeunit X::Root".into());
        snap.callsite_index
            .push(cs_ev("cs1", "app:Codeunit:1#root", "ws:src/X.al", 12));
        std::sync::Arc::make_mut(&mut snap.callsite_resolutions).push(resolution(
            "cs1",
            "app:Codeunit:1#root",
            "IFoo.Bar",
            "polymorphic",
            Some(vec![
                "app:Codeunit:2#impl".into(),
                "app:Codeunit:3#impl".into(),
            ]),
            Some(true),
        ));

        let r = unresolved_cone(&snap, "app:Codeunit:1#root");
        assert_eq!(r.items.len(), 1, "polymorphic row must be included");
        let it = &r.items[0];
        assert_eq!(it.status, "polymorphic");
        assert_eq!(it.open_world, Some(true));
        assert_eq!(
            it.candidates.as_ref().map(|v| v.len()),
            Some(2),
            "candidates carried"
        );
        assert_eq!(it.callsite_file.as_deref(), Some("ws:src/X.al"));
        assert_eq!(it.callsite_line, Some(12));
        assert_eq!(it.owning_routine, "app:Codeunit:1#root");
        assert_eq!(it.owning_routine_display, "Codeunit X::Root");
    }

    /// #160: items equal on the old key (routine, file, line, callee) kept the
    /// hash map's order, so `digest --deterministic` swapped two
    /// `WordTemplates.Merge` rows between runs. Each `unresolved_cone` call
    /// builds a fresh map with a fresh hash seed, so 32 runs over both input
    /// orders all agreeing is the determinism check.
    #[test]
    fn ties_on_the_old_key_sort_by_column_candidates_then_callsite_id() {
        let root = "app:Codeunit:1#root";
        let cands = |a: &str, b: &str| Some(vec![a.to_string(), b.to_string()]);
        let mut rows = vec![
            // No anchor (the real case): only candidates and the id differ.
            resolution("csZ", root, "W.Merge", "ambiguous", cands("c0", "c1"), None),
            resolution("csA", root, "W.Merge", "ambiguous", cands("c2", "c3"), None),
            resolution("csN", root, "W.Merge", "ambiguous", cands("c0", "c1"), None),
            resolution("csM", root, "W.Merge", "ambiguous", cands("c0", "c1"), None),
            // Same file and line, different column.
            resolution("csP", root, "W.Merge", "unresolved", None, None),
            resolution("csQ", root, "W.Merge", "unresolved", None, None),
        ];
        let mut p = cs_ev("csP", root, "ws:src/X.al", 12);
        p.start_column = 8;
        let mut q = cs_ev("csQ", root, "ws:src/X.al", 12);
        q.start_column = 4;
        let expected = ["csM", "csN", "csZ", "csA", "csQ", "csP"];
        for run in 0..32 {
            let mut snap = empty_snap();
            snap.callsite_index = vec![p.clone(), q.clone()];
            snap.callsite_resolutions = rows.clone().into();
            let got: Vec<String> = unresolved_cone(&snap, root)
                .items
                .into_iter()
                .map(|i| i.callsite_id)
                .collect();
            assert_eq!(got, expected, "run {run}");
            rows.reverse();
        }
    }

    /// Final panel F1-O3: the column only breaks the old key's ties. Two items
    /// on one file and line with DIFFERENT callees keep the old order
    /// (callee), whatever their columns.
    #[test]
    fn the_callee_sorts_before_the_column() {
        let root = "app:Codeunit:1#root";
        let mut snap = empty_snap();
        let mut r = cs_ev("csR", root, "ws:src/X.al", 12);
        r.start_column = 9;
        let mut s = cs_ev("csS", root, "ws:src/X.al", 12);
        s.start_column = 2;
        snap.callsite_index = vec![r, s];
        *std::sync::Arc::make_mut(&mut snap.callsite_resolutions) = vec![
            resolution("csS", root, "B.Second", "unresolved", None, None),
            resolution("csR", root, "A.First", "unresolved", None, None),
        ];
        let got: Vec<String> = unresolved_cone(&snap, root)
            .items
            .into_iter()
            .map(|i| i.callsite_id)
            .collect();
        assert_eq!(got, ["csR", "csS"]);
    }

    #[test]
    fn resolved_and_builtin_rows_excluded() {
        let mut snap = empty_snap();
        let ids = std::sync::Arc::make_mut(&mut snap.identities);
        ids.stable_ids.push("r#1".into());
        ids.display_names.push("R::One".into());
        let rows = std::sync::Arc::make_mut(&mut snap.callsite_resolutions);
        rows.push(resolution("csA", "r#1", "A", "resolved", None, None));
        rows.push(resolution("csB", "r#1", "B", "builtin", None, None));
        let r = unresolved_cone(&snap, "r#1");
        assert!(r.items.is_empty(), "resolved + builtin are excluded");
    }

    #[test]
    fn depth_cap_truncation_only_on_unvisited_edge() {
        // ORACLE (#13): with maxDepth forced low via a deep chain, truncated=true only
        // when an outgoing edge points to an UNVISITED node. We build a chain longer
        // than DEFAULT_MAX_DEPTH so the cap trips on an unvisited target.
        let mut snap = empty_snap();
        // Build a linear chain r0 -> r1 -> ... -> r(N) with N > maxDepth.
        let n = (DEFAULT_MAX_DEPTH as usize) + 5;
        for i in 0..=n {
            let id = format!("r#{i}");
            let ids = std::sync::Arc::make_mut(&mut snap.identities);
            ids.stable_ids.push(id.clone());
            ids.display_names.push(format!("R::{i}"));
        }
        for i in 0..n {
            let cs = format!("cs{i}");
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(SnapshotGraphEdge::DirectCall {
                kind: "direct-call",
                callsite_id: cs.clone(),
                from: format!("r#{i}"),
                to: format!("r#{}", i + 1),
                source_anchor: SnapshotSourceAnchor {
                    source_unit_id: "ws:src/Chain.al".into(),
                    range: SnapshotRange {
                        start_line: i as u32,
                        start_column: 0,
                        end_line: i as u32,
                        end_column: 1,
                    },
                    enclosing_routine_id: format!("r#{i}"),
                    syntax_kind: "call_expression".into(),
                },
                edge_id: format!("e{i}"),
            });
        }
        let r = unresolved_cone(&snap, "r#0");
        assert!(
            r.traversal.truncated,
            "a chain longer than maxDepth must truncate on an unvisited edge"
        );
        assert_eq!(r.traversal.max_depth, DEFAULT_MAX_DEPTH);
    }

    #[test]
    fn no_truncation_when_all_targets_visited() {
        // A short chain entirely within maxDepth → not truncated.
        let mut snap = empty_snap();
        for i in 0..=2 {
            let ids = std::sync::Arc::make_mut(&mut snap.identities);
            ids.stable_ids.push(format!("r#{i}"));
            ids.display_names.push(format!("R::{i}"));
        }
        for i in 0..2 {
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(SnapshotGraphEdge::DirectCall {
                kind: "direct-call",
                callsite_id: format!("cs{i}"),
                from: format!("r#{i}"),
                to: format!("r#{}", i + 1),
                source_anchor: SnapshotSourceAnchor {
                    source_unit_id: "ws:src/Chain.al".into(),
                    range: SnapshotRange {
                        start_line: 0,
                        start_column: 0,
                        end_line: 0,
                        end_column: 1,
                    },
                    enclosing_routine_id: format!("r#{i}"),
                    syntax_kind: "call_expression".into(),
                },
                edge_id: format!("e{i}"),
            });
        }
        let r = unresolved_cone(&snap, "r#0");
        assert!(!r.traversal.truncated);
    }

    /// Round-2 n07: the walk counts the dependency routines it visits (the
    /// tree's boundary rule; the root never counts), effects or not, so a
    /// cone whose only dependency calls carry no effect still says it
    /// reaches dependency code. Hand-stated: `r#0` (workspace) calls `r#1`
    /// (workspace), which calls `d#2` (dependency), which calls `d#3`.
    ///
    /// DISCRIMINATION (2026-11-06): counting nothing (`dependency_routines`
    /// set to 0 in `unresolved_cone`) fails at "2 dependency routines";
    /// restored, passes.
    #[test]
    fn the_walk_counts_the_dependency_routines_it_reaches() {
        let mut snap = empty_snap();
        let ids = ["r#0", "r#1", "d#2", "d#3"];
        for id in ids {
            let t = std::sync::Arc::make_mut(&mut snap.identities);
            t.stable_ids.push(id.into());
            t.display_names.push(id.into());
        }
        for (i, w) in ids.windows(2).enumerate() {
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(SnapshotGraphEdge::DirectCall {
                kind: "direct-call",
                callsite_id: format!("cs{i}"),
                from: w[0].into(),
                to: w[1].into(),
                source_anchor: SnapshotSourceAnchor {
                    source_unit_id: "ws:src/Chain.al".into(),
                    range: SnapshotRange {
                        start_line: 0,
                        start_column: 0,
                        end_line: 0,
                        end_column: 1,
                    },
                    enclosing_routine_id: w[0].into(),
                    syntax_kind: "call_expression".into(),
                },
                edge_id: format!("e{i}"),
            });
        }
        assert_eq!(
            unresolved_cone(&snap, "r#0").traversal.dependency_routines,
            0,
            "no boundary rule (single-app): none"
        );
        snap.boundary = Some(crate::engine::l5::snapshot::BoundaryRule {
            dependency_app: ["d#2", "d#3"]
                .into_iter()
                .map(|d| (d.to_string(), std::sync::Arc::from("Dep")))
                .collect(),
        });
        assert_eq!(
            unresolved_cone(&snap, "r#0").traversal.dependency_routines,
            2,
            "2 dependency routines"
        );
        assert_eq!(
            unresolved_cone(&snap, "d#2").traversal.dependency_routines,
            1,
            "a dependency root does not count itself"
        );
    }

    /// TLS-17: the shared indexes' bucket order. `r#0` calls `r#3`, `r#1`
    /// and `r#2`, listed in that (unsorted) order, under a visit cap of 2
    /// (the root and one callee): which callee is visited is decided by the
    /// order of `r#0`'s outgoing bucket. The production search over
    /// `ConeIndexes` equals the verbatim pre-TLS-17 search.
    /// Preconditions: the first listed callee is not the smallest (so an
    /// unsorted bucket would visit another one), and the cap was hit.
    /// DISCRIMINATION: dropping the bucket sort in `ConeIndexes::new` visits
    /// `r#3` instead of `r#1` and fails it.
    #[test]
    fn shared_indexes_keep_the_bucket_order_under_the_visit_cap() {
        let mut snap = empty_snap();
        for i in 0..4 {
            let ids = std::sync::Arc::make_mut(&mut snap.identities);
            ids.stable_ids.push(format!("r#{i}"));
            ids.display_names.push(format!("R::{i}"));
        }
        for (n, to) in [3, 1, 2].into_iter().enumerate() {
            std::sync::Arc::make_mut(&mut snap.typed_edges).push(SnapshotGraphEdge::DirectCall {
                kind: "direct-call",
                callsite_id: format!("cs{n}"),
                from: "r#0".into(),
                to: format!("r#{to}"),
                source_anchor: SnapshotSourceAnchor {
                    source_unit_id: "ws:src/Fan.al".into(),
                    range: SnapshotRange {
                        start_line: n as u32,
                        start_column: 0,
                        end_line: n as u32,
                        end_column: 1,
                    },
                    enclosing_routine_id: "r#0".into(),
                    syntax_kind: "call_expression".into(),
                },
                edge_id: format!("e{n}"),
            });
            // Each callee owns one unresolved site, so the visited callee
            // shows in the items too.
            std::sync::Arc::make_mut(&mut snap.callsite_resolutions).push(resolution(
                &format!("u{to}"),
                &format!("r#{to}"),
                &format!("IFoo{to}.Bar"),
                "unresolved",
                None,
                None,
            ));
        }
        let first = snap.typed_edges[0].edge_to().unwrap().to_string();
        assert_ne!(
            first, "r#1",
            "precondition: the first listed callee is not the smallest"
        );
        let cap = 2;
        let got = unresolved_cone_in(
            &snap,
            &ConeIndexes::new(&snap),
            "r#0",
            DEFAULT_MAX_DEPTH,
            cap,
        );
        let want = unresolved_cone_legacy(&snap, "r#0", DEFAULT_MAX_DEPTH, cap);
        assert!(
            want.traversal.truncated,
            "precondition: the visit cap was hit"
        );
        assert_eq!(got.visited_ids, want.visited_ids);
        assert_eq!(format!("{:?}", got.items), format!("{:?}", want.items));
        assert_eq!(
            format!("{:?}", got.traversal),
            format!("{:?}", want.traversal)
        );
        assert!(
            want.visited_ids.contains("r#1"),
            "the sorted bucket visits r#1"
        );
    }
}
