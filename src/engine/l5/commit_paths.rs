//! ENG-756 part A: the route from a routine to a `Commit()` its code cone proves.
//!
//! A d35 subscriber is "yes" when its code cone's [`MAY_COMMIT`] bit is set. That bit is
//! folded over the cone's graph `G'`, so a route shown for it must use the edges the fold
//! uses and the guards the fold applies. Both come from the cone itself, not re-derived:
//! - the graph is [`build_cut_typed_edge_graph`] over the Cone payload: dead sites,
//!   unresolved object runs and what only a configured workflow runs (ENG-762) left out, as
//!   the fold leaves them;
//! - the starts are the direct facts the fold sets [`MAY_COMMIT`] for: `commit` on
//!   `transaction`, a checked run's own commit ([`RUN_COMMIT`]) and one in a configured arm
//!   ([`configured_fact_test`]) left out;
//! - a constant-argument guard ([`crate::engine::l4::param_guard`]) is carried across each
//!   edge by [`carry_reqs`], the cone's own step: a call whose literal argument rules the
//!   Commit out is no route.
//!
//! The search runs backward, breadth first, from every Commit at once, over states
//! `(routine, requirements in its frame)`, so each subscriber gets a shortest route (fewest
//! hops) in one pass. A subscriber's own parameters are unknown, so any requirement left at
//! it is a possible route (as the fold reads a guarded fact at its subject). Ties go by the
//! order of the starts (routine id, then the Commit's operation id) and, at each routine, of
//! its callers (call site or operation id, caller id, edge key): one answer for every run.
//!
//! The fold keeps no guard at a routine of a recursive SCC (no frame there), which the first
//! search does. So when it finds no route for a subscriber the bit proves, a second search
//! follows the fold's two looser rules: no guard at exactly those routines
//! ([`CommitRoutes::recursive`]), and at the subscriber itself not the condition its own call
//! stands under (`inherited_facts_for_singleton` passes none). Everywhere else guards apply.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::engine::l4::capability_cone::capability_via_for_edge_kind;
use crate::engine::l4::capability_cone::{
    CapabilityFact, CutEdges, DeadSites, RUN_COMMIT, TypedEdgeGraph, TypedOutEdge,
    build_cut_typed_edge_graph, configured_fact_test, guard_frames, site_reqs,
};
use crate::engine::l4::param_guard::{FrameGuards, Req};
use crate::engine::l4::pd_solve::carry_reqs;
use crate::engine::l4::scc::{SccInputGraph, tarjan_scc};
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{anchor_of, table_event_runs_nothing};
use crate::engine::l5::finding::EvidenceStep;
use crate::program::model::workspace::{Model, ModelRoutine};

/// One hop of a route: `from` runs `edge.to` through `edge`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hop<'g> {
    pub from: &'g str,
    pub edge: &'g TypedOutEdge,
}

/// A route: the hops from the subscriber, then the routine holding the Commit and the
/// Commit's witness operation id.
#[derive(Debug, Clone)]
pub(crate) struct Route<'g> {
    pub hops: Vec<Hop<'g>>,
    pub commit_routine: &'g str,
    pub commit_operation: Option<&'g str>,
}

/// Whether `f` is a fact the fold counts for [`MAY_COMMIT`] (`cone_derived`'s rule).
pub(crate) fn is_may_commit_fact(f: &CapabilityFact) -> bool {
    f.op == "commit"
        && f.resource_kind == "transaction"
        && f.resource_id.as_deref() != Some(RUN_COMMIT)
}

/// The graph, the guard frames and the routines one search reads. Built once per detector
/// run, only when a subscriber needs a route.
pub(crate) struct CommitRoutes<'a> {
    graph: TypedEdgeGraph,
    frames: HashMap<String, FrameGuards>,
    by_id: HashMap<&'a str, &'a ModelRoutine>,
    /// Commit facts per routine, sorted by (routine id, witness op).
    starts: Vec<(&'a str, &'a CapabilityFact)>,
}

/// ENG-1026: the fold's graph (module doc) without the table-event edges that run nothing
/// ([`table_event_runs_nothing`]), which the fold keeps, the configured edges it cuts, and whether
/// there were any such events.
pub(crate) fn graph_without_idle_events(
    resolved: &Model,
    ctx: &DetectorContext,
) -> (TypedEdgeGraph, CutEdges, bool) {
    let dead = DeadSites::of(&resolved.workspace.routines);
    let (mut graph, cut) = build_cut_typed_edge_graph(&ctx.cone, &[], &dead);
    let mut idle = false;
    for (from, edges) in &mut graph.outgoing {
        edges.retain(|e| {
            let nothing = e.kind == "table-event"
                && e.operation_id
                    .as_deref()
                    .is_some_and(|op| table_event_runs_nothing(ctx, from, op, &e.to));
            idle |= nothing;
            !nothing
        });
    }
    (graph, cut, idle)
}

/// The routines whose code, followed over `graph`, is not all known: the fold's rules for a partial
/// coverage (`coverage_cone_for_scc`, and `apply_configured_overlay` for what `cut` holds). It
/// follows a call its literal argument rules out, so it may name a routine the fold does not.
pub(crate) fn reaching_a_gap(
    graph: &TypedEdgeGraph,
    cut: &CutEdges,
    ctx: &DetectorContext,
) -> HashSet<String> {
    let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
    for (from, edges) in &graph.outgoing {
        for e in edges {
            callers.entry(&e.to).or_default().push(from);
        }
    }
    // An object run without a target (`unresolved_sources`, `CutEdges::holes`) is among these: it
    // always leaves an uncertainty on its routine too.
    let gaps = ctx.summaries.iter().filter(|(_, s)| {
        let own = s.coverage.as_ref().map(|c| c.direct_status.as_str());
        own != Some("complete")
    });
    let mut todo: Vec<&str> = gaps.map(|(id, _)| id.as_str()).collect();
    // A dispatcher whose configured arms are not all known.
    let partial = |id: &String| {
        let s = ctx.summaries.get(id);
        s.is_some_and(|s| s.inherited_status() != "complete")
    };
    let arms = cut.targets.iter().filter(|(_, to)| to.iter().any(partial));
    todo.extend(arms.map(|(d, _)| d.as_str()));
    let mut out = HashSet::new();
    while let Some(id) = todo.pop() {
        if out.insert(id.to_string()) {
            todo.extend(callers.get(id).into_iter().flatten());
        }
    }
    out
}

type State<'g> = (&'g str, Vec<Req>);

/// How a state was reached: the Commit it starts at, or the edge to the state nearer it.
#[derive(Clone)]
enum Link<'g> {
    Start(&'g CapabilityFact),
    Via(&'g TypedOutEdge, State<'g>),
}

impl<'a> CommitRoutes<'a> {
    pub(crate) fn build(
        resolved: &'a Model,
        ctx: &'a DetectorContext,
        unions: &'a [ModelRoutine],
        graph: TypedEdgeGraph,
    ) -> Self {
        let routines = &resolved.workspace.routines;
        // As the cone builds them: a collided id's row holds every arm's sites.
        let by_id = crate::program::model::projection::by_id_with_site_unions(routines, unions);
        let frames = guard_frames(&graph, routines, &by_id, &resolved.calls.platform_sites);
        let mut starts: Vec<(&str, &CapabilityFact)> = Vec::new();
        for (id, s) in &ctx.summaries {
            let in_arm = configured_fact_test(id, &resolved.calls.configured);
            for f in s.capability_facts_direct.iter() {
                if is_may_commit_fact(f) && !in_arm(f) {
                    starts.push((id.as_str(), f));
                }
            }
        }
        starts.sort_by(|a, b| {
            (
                a.0,
                a.1.witness_operation_id.as_deref(),
                a.1.witness_callsite_id.as_deref(),
            )
                .cmp(&(
                    b.0,
                    b.1.witness_operation_id.as_deref(),
                    b.1.witness_callsite_id.as_deref(),
                ))
        });
        CommitRoutes {
            graph,
            frames,
            by_id,
            starts,
        }
    }

    /// A shortest route to a Commit for each of `targets` (see the module doc). A target with
    /// none is absent: the caller's bit and this search disagree.
    pub(crate) fn routes<'s>(&'s self, targets: &BTreeSet<&str>) -> BTreeMap<String, Route<'s>> {
        let mut out = self.search(targets, None);
        let missing: BTreeSet<&str> = targets
            .iter()
            .copied()
            .filter(|t| !out.contains_key(*t))
            .collect();
        if !missing.is_empty() {
            out.extend(self.search(&missing, Some(&self.recursive())));
        }
        out
    }

    /// The routines of the graph's recursive SCCs, where the fold keeps no guard
    /// (`fact_cone_for_scc` without its anchor).
    fn recursive(&self) -> HashSet<String> {
        let edges_by_from: HashMap<String, Vec<String>> = self
            .graph
            .outgoing
            .iter()
            .map(|(from, list)| (from.clone(), list.iter().map(|e| e.to.clone()).collect()))
            .collect();
        // This graph is built without a node list; every member of a cycle is a caller.
        let nodes: Vec<String> = edges_by_from.keys().cloned().collect();
        tarjan_scc(&SccInputGraph {
            nodes: &nodes,
            edges_by_from: &edges_by_from,
        })
        .sccs
        .into_iter()
        .filter(|s| s.recursive)
        .flat_map(|s| s.members)
        .collect()
    }

    /// `recursive`: the second search (module doc), with the routines where no guard holds.
    fn search<'s>(
        &'s self,
        targets: &BTreeSet<&str>,
        recursive: Option<&HashSet<String>>,
    ) -> BTreeMap<String, Route<'s>> {
        let unguarded = |id: &str| recursive.is_some_and(|r| r.contains(id));
        // Callers per routine, in the tie order (module doc).
        let mut incoming: HashMap<&str, Vec<(&str, &TypedOutEdge)>> = HashMap::new();
        for (from, list) in &self.graph.outgoing {
            for e in list {
                incoming
                    .entry(e.to.as_str())
                    .or_default()
                    .push((from.as_str(), e));
            }
        }
        for list in incoming.values_mut() {
            list.sort_by(|a, b| {
                (a.1.site(), a.0, &a.1.sort_key).cmp(&(b.1.site(), b.0, &b.1.sort_key))
            });
        }

        let mut links: HashMap<State<'s>, Link<'s>> = HashMap::new();
        let mut queue: VecDeque<State<'s>> = VecDeque::new();
        let mut found: BTreeMap<&'s str, Link<'s>> = BTreeMap::new();
        let reach = |st: State<'s>,
                     link: Link<'s>,
                     links: &mut HashMap<State<'s>, Link<'s>>,
                     queue: &mut VecDeque<State<'s>>,
                     found: &mut BTreeMap<&'s str, Link<'s>>| {
            if links.contains_key(&st) {
                return;
            }
            if targets.contains(st.0) && !found.contains_key(st.0) {
                found.insert(st.0, link.clone());
            }
            links.insert(st.clone(), link);
            queue.push_back(st);
        };
        for &(id, f) in &self.starts {
            let reqs = if unguarded(id) {
                Vec::new()
            } else {
                self.frames
                    .get(id)
                    .and_then(|fg| site_reqs(fg, f))
                    .cloned()
                    .unwrap_or_default()
            };
            reach(
                (id, reqs),
                Link::Start(f),
                &mut links,
                &mut queue,
                &mut found,
            );
        }
        while let Some(st) = queue.pop_front() {
            if found.len() == targets.len() {
                break;
            }
            let Some(callers) = incoming.get(st.0) else {
                continue;
            };
            for &(from, e) in callers {
                let reqs = if unguarded(from) {
                    Vec::new()
                } else {
                    let frame = self.frames.get(from);
                    let edge_reqs: &[Req] = match (frame, e.site()) {
                        (Some(fg), Some(s)) => fg.by_site.get(s).map_or(&[], Vec::as_slice),
                        _ => &[],
                    };
                    let caller = self.by_id.get(from).copied();
                    let callee = self.by_id.get(st.0).copied();
                    match carry_reqs(&st.1, e, caller, callee, frame, edge_reqs) {
                        Some(r) => r,
                        None => {
                            // The route may end here, but goes on to no caller of `from`.
                            if recursive.is_some()
                                && targets.contains(from)
                                && !found.contains_key(from)
                                && carry_reqs(&st.1, e, caller, callee, frame, &[]).is_some()
                            {
                                found.insert(from, Link::Via(e, st.clone()));
                            }
                            continue;
                        }
                    }
                };
                reach(
                    (from, reqs),
                    Link::Via(e, st.clone()),
                    &mut links,
                    &mut queue,
                    &mut found,
                );
            }
        }

        let mut out = BTreeMap::new();
        for (&target, first) in &found {
            let mut hops = Vec::new();
            let mut from = target;
            let mut link = first;
            let commit = loop {
                match link {
                    Link::Start(f) => break (from, f.witness_operation_id.as_deref()),
                    Link::Via(edge, next) => {
                        hops.push(Hop { from, edge });
                        from = next.0;
                        link = links.get(next).expect("a reached state has a link");
                    }
                }
            };
            out.insert(
                target.to_string(),
                Route {
                    hops,
                    commit_routine: commit.0,
                    commit_operation: commit.1,
                },
            );
        }
        out
    }

    /// The evidence steps of `route`: one per hop, at the caller's call site (or the operation
    /// that fires a trigger, else the caller's header), then the Commit itself.
    /// `None` when a routine on it is not in the model (the caller then says no route).
    pub(crate) fn steps(&self, route: &Route<'_>) -> Option<Vec<EvidenceStep>> {
        let mut out = Vec::with_capacity(route.hops.len() + 1);
        for hop in &route.hops {
            let r = self.by_id.get(hop.from).copied()?;
            let e = hop.edge;
            // A platform event a call raises carries that call site's id as its operation id.
            let call = e
                .site()
                .and_then(|site| r.call_sites.iter().find(|c| c.id == site));
            // `FieldRef.Validate` and the like are effect operations only, no operation sites.
            let operation = || {
                let op = e.operation_id.as_deref()?;
                let sites = r.operation_sites.iter().map(|o| (&o.id, &o.source_anchor));
                let effects = r.effect_operations().map(|o| (&o.id, &o.source_anchor));
                let hit = sites.chain(effects).find(|(id, _)| *id == op);
                hit.map(|(_, anchor)| anchor)
            };
            let anchor = call
                .map(|c| &c.source_anchor)
                .or_else(operation)
                .unwrap_or(&r.source_anchor);
            let callee_row = self.by_id.get(e.to.as_str());
            let callee = callee_row.map_or(e.to.as_str(), |c| c.name.as_str());
            let verb = match capability_via_for_edge_kind(&e.kind) {
                "object-run" => "runs",
                "event-dispatch" => "raises an event handled by",
                "implicit-trigger" => "fires trigger",
                // AL calls no trigger: a call-shaped edge into one is a run on an object
                // variable (`ReasonPage.RunModal()` is a `variable-typed-call`).
                _ if callee_row.is_some_and(|c| c.kind == "trigger") => "runs",
                _ => "calls",
            };
            out.push(EvidenceStep {
                routine_id: hop.from.to_string(),
                operation_id: e
                    .operation_id
                    .clone()
                    .filter(|op| call.is_none_or(|c| c.id != *op)),
                callsite_id: call.map(|c| c.id.clone()).or_else(|| e.callsite.clone()),
                loop_id: None,
                source_anchor: anchor_of(anchor, r),
                note: format!("{verb} {callee}"),
            });
        }
        let r = self.by_id.get(route.commit_routine).copied()?;
        let anchor = route
            .commit_operation
            .and_then(|op| r.operation_sites.iter().find(|o| o.id == op))
            .map_or(&r.source_anchor, |o| &o.source_anchor);
        out.push(EvidenceStep {
            routine_id: route.commit_routine.to_string(),
            operation_id: route.commit_operation.map(str::to_string),
            callsite_id: None,
            loop_id: None,
            source_anchor: anchor_of(anchor, r),
            note: "Commit".to_string(),
        });
        Some(out)
    }
}

#[cfg(test)]
#[path = "commit_paths_tests.rs"]
mod tests;
