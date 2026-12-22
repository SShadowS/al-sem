//! ENG-757: the calls by which a routine comes to write or read a table, for a finding that must
//! show them (d44).
//!
//! A routine's cone row ([`crate::engine::l4::cone_derived`]) says THAT it writes the table; this
//! finds one shortest chain of calls to an operation that does. It crosses the edges the row's
//! fold crosses: not those at a dead call site, nor what only a configured workflow runs
//! (ENG-762: the cut graph, and no operation in an arm). A chain counts only when the operation still
//! touches the PHYSICAL table for this caller, so the search runs backwards from the operations
//! and carries the record's temporary state and the guards over each call ([`cross_edge`]), as
//! the producer solve does.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::engine::l4::capability_cone::{
    CapabilityFact, DeadSites, TypedEdgeGraph, build_cut_typed_edge_graph, configured_fact_test,
    guard_frames, site_of, site_reqs,
};
use crate::engine::l4::combined_graph::TypedEdge;
use crate::engine::l4::cone_derived::{fact_is_known_temp, write_op_bit};
use crate::engine::l4::param_guard::Req;
use crate::engine::l4::pd_solve::cross_edge;
use crate::engine::l4::summary::TempState;
use crate::program::model::workspace::{Model, ModelRoutine};

use super::detector_context::DetectorContext;

/// One call of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hop {
    pub from: String,
    pub to: String,
    /// The call site, or the record operation that runs a trigger; `None` for an event's raise to
    /// its subscriber.
    pub site: Option<String>,
}

/// The calls from a routine to an operation on the table, and that operation. No hop: the
/// routine does it itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TablePath {
    pub hops: Vec<Hop>,
    /// The routine that touches the table, the operation's site in it and what it does.
    pub routine: String,
    pub site: Option<String>,
    pub op: &'static str,
}

/// What a path must end in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Touch {
    Write,
    Read,
}

/// The program's edges, indexed for [`TablePaths::find`].
pub(crate) struct TablePaths<'a> {
    model: &'a Model,
    ctx: &'a DetectorContext<'a>,
    /// The edges with a target, by caller.
    edges: HashMap<&'a str, Vec<&'a TypedEdge>>,
    dead: DeadSites<'a>,
}

/// A table's operation as `routine` sees it, and the step before it on the way there.
struct State<'g> {
    routine: &'g str,
    temp: TempState,
    reqs: Vec<Req>,
    /// The hop to the state this one was reached from; `None`: `fact` is `routine`'s own.
    next: Option<(usize, Hop)>,
    fact: &'g CapabilityFact,
}

impl<'a> TablePaths<'a> {
    pub(crate) fn new(model: &'a Model, ctx: &'a DetectorContext<'a>) -> Self {
        let mut edges: HashMap<&str, Vec<&TypedEdge>> = HashMap::new();
        for e in ctx.cone.iter().filter(|e| e.to.is_some()) {
            edges.entry(e.from.as_str()).or_default().push(e);
        }
        TablePaths {
            model,
            ctx,
            edges,
            dead: DeadSites::of(&model.workspace.routines),
        }
    }

    fn touches(&self, routine: &str, table: &str, touch: Touch) -> bool {
        let cone = self.ctx.cone_derived.code_only();
        match touch {
            Touch::Write => cone.writes_physical_table(routine, table),
            Touch::Read => cone.reads_physical_table(routine, table),
        }
    }

    /// A shortest path from each of `from` to an operation on `table`. A routine without one is
    /// left out.
    pub(crate) fn find(
        &self,
        table: &str,
        touch: Touch,
        from: &BTreeSet<&str>,
    ) -> BTreeMap<String, TablePath> {
        // Every routine on some way there: only one whose own row holds the table can be. A
        // parameter-dependent record counts as physical in the row, so this drops no way.
        let mut on_the_way: BTreeSet<&str> = BTreeSet::new();
        let mut queue: VecDeque<&str> = from
            .iter()
            .filter_map(|id| self.ctx.routine_by_id.get_key_value(id).map(|(k, _)| *k))
            .filter(|id| self.touches(id, table, touch))
            .collect();
        on_the_way.extend(&queue);
        let mut typed: Vec<TypedEdge> = Vec::new();
        while let Some(id) = queue.pop_front() {
            for e in self.edges.get(id).into_iter().flatten() {
                // All of them, for the guard frames below.
                typed.push((*e).clone());
                let to = e.to.as_deref().expect("indexed with a target");
                if !on_the_way.contains(to) && self.touches(to, table, touch) {
                    on_the_way.insert(to);
                    queue.push_back(to);
                }
            }
        }

        // Leaves out the edges at a dead site and those in a configured arm.
        let (graph, _) = build_cut_typed_edge_graph(&typed, &[], &self.dead);
        self.search(table, touch, from, &on_the_way, &graph)
    }

    fn search(
        &self,
        table: &str,
        touch: Touch,
        from: &BTreeSet<&str>,
        on_the_way: &BTreeSet<&str>,
        graph: &TypedEdgeGraph,
    ) -> BTreeMap<String, TablePath> {
        let by_id = &self.ctx.routine_by_id;
        let rows = |id: &str| -> Vec<&ModelRoutine> {
            by_id
                .get(id)
                .into_iter()
                .flat_map(|r| self.ctx.arm_rows.rows_or(id, r))
                .collect()
        };
        let frames = guard_frames(
            graph,
            on_the_way.iter().flat_map(|id| rows(id)),
            by_id,
            &self.model.calls.platform_sites,
        );
        let mut callers: HashMap<&str, Vec<_>> = HashMap::new();
        for from in on_the_way {
            for e in graph.outgoing.get(*from).into_iter().flatten() {
                if on_the_way.contains(e.to.as_str()) {
                    callers.entry(e.to.as_str()).or_default().push((*from, e));
                }
            }
        }

        let mut states: Vec<State> = Vec::new();
        let mut seen: HashSet<(&str, TempState, Vec<Req>)> = HashSet::new();
        for id in on_the_way {
            let Some(summary) = self.ctx.summaries.get(*id) else {
                continue;
            };
            let in_arm = configured_fact_test(id, &self.model.calls.configured);
            for fact in summary.capability_facts_direct.iter() {
                let wanted = match touch {
                    Touch::Write => write_op_bit(fact.op).is_some(),
                    Touch::Read => fact.op == "read",
                };
                if !wanted
                    || fact.resource_kind != "table"
                    || fact.resource_id.as_deref() != Some(table)
                    || fact_is_known_temp(fact)
                    || in_arm(fact)
                {
                    continue;
                }
                let reqs = frames
                    .get(*id)
                    .and_then(|f| site_reqs(f, fact))
                    .cloned()
                    .unwrap_or_default();
                let temp = temp_of(fact);
                if seen.insert((id, temp.clone(), reqs.clone())) {
                    states.push(State {
                        routine: id,
                        temp,
                        reqs,
                        next: None,
                        fact,
                    });
                }
            }
        }

        // Breadth first: the first state at a routine is on a shortest path from it.
        let mut out: BTreeMap<String, TablePath> = BTreeMap::new();
        let mut at = 0;
        while at < states.len() && out.len() < from.len() {
            let routine = states[at].routine;
            if from.contains(routine) && !out.contains_key(routine) {
                out.insert(routine.to_string(), path_from(&states, at));
            }
            for (caller, edge) in callers.get(routine).into_iter().flatten() {
                let frame = frames.get(*caller);
                let edge_reqs = frame
                    .zip(edge.site())
                    .and_then(|(f, site)| f.by_site.get(site))
                    .map_or(&[][..], Vec::as_slice);
                let site_row = edge
                    .site()
                    .and_then(|site| self.ctx.routine_for_site(caller, site))
                    .or_else(|| by_id.get(caller).copied());
                let crossed = cross_edge(
                    &states[at].temp,
                    &states[at].reqs,
                    edge,
                    site_row,
                    by_id.get(routine).copied(),
                    frame,
                    edge_reqs,
                );
                // Contradicted, or a temporary record for this caller: no way from here.
                let Some((temp, reqs)) = crossed.filter(|(t, _)| *t != TempState::Known(true))
                else {
                    continue;
                };
                if seen.insert((caller, temp.clone(), reqs.clone())) {
                    let hop = Hop {
                        from: (*caller).to_string(),
                        to: routine.to_string(),
                        site: edge.site().map(str::to_string),
                    };
                    let fact = states[at].fact;
                    states.push(State {
                        routine: caller,
                        temp,
                        reqs,
                        next: Some((at, hop)),
                        fact,
                    });
                }
            }
            at += 1;
        }
        out
    }
}

fn temp_of(fact: &CapabilityFact) -> TempState {
    use crate::engine::l4::capability_cone::CapabilityExtra;
    match &fact.extra {
        Some(CapabilityExtra::Table {
            temp_state: Some(t),
            ..
        }) => TempState::from_p(t),
        _ => TempState::Unknown,
    }
}

fn path_from(states: &[State], mut at: usize) -> TablePath {
    let mut hops = Vec::new();
    while let Some((next, hop)) = &states[at].next {
        hops.push(hop.clone());
        at = *next;
    }
    let State { routine, fact, .. } = &states[at];
    TablePath {
        hops,
        routine: (*routine).to_string(),
        site: site_of(&fact.witness_callsite_id, &fact.witness_operation_id).map(str::to_string),
        op: fact.op,
    }
}
