//! #69 D1 — the transitive producer solve.
//!
//! A PRODUCER is one raw direct table fact whose temp state is
//! `parameter-dependent` in its owner's frame. Producers never enter the
//! shared capability cone: a cone entry is copied unchanged into every
//! ancestor, and a PD temp state means something only in its owner's frame.
//! Instead this solve runs a product-state graph over the TYPED edges (pattern:
//! `db_effect_solver::solve_pd_reachability`). A state `(p, r, t, reqs)` says:
//! in routine `r`'s frame, producer `p`'s write has temp state `t` and happens
//! only under `reqs`. The seed is `(p, owner(p), PD(i0), site reqs of p)`; each
//! typed caller edge applies [`cross_edge`]. No state stops: a known or unknown
//! state keeps propagating, so a guard a caller introduces farther up still
//! applies. Every routine that reaches a producer therefore holds its OWN
//! states for it, and the cone's per-routine walks read them as candidates
//! (`ResolvedByRoutine`, the spec's D1.3 uses (a) and (b)).
//!
//! Termination: the visited set is the state tuple. `t` is drawn from the
//! producer's observed parameter indices and three constants, and `reqs` from
//! the observed literals, so the state space is finite even on cycles.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::capability_cone::{
    CapabilityExtra, CapabilityFact, TypedEdgeGraph, TypedOutEdge, method_choice, producer_param,
    site_reqs,
};
use super::param_guard::{FrameGuards, Req, across_edge, conjoin};
use super::summary::TempState;
use super::summary_runner::{
    event_param_temp_state, event_publisher_param, pd_temp_state_at_callsite,
    trigger_receiver_temp_state,
};
use crate::engine::census::Tally;
use crate::program::model::workspace::ModelRoutine;

/// Index into `ConeArena::states`.
pub type StateIx = usize;

/// One solve state `(p, r, t, reqs)`: in routine `routine`'s frame, producer
/// `producer`'s write has temp state `t` and happens only under `reqs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConeState {
    /// Index into `ConeArena::producers`.
    pub producer: usize,
    /// Internal routine id (the cone's id, NOT the stable id).
    pub routine: Arc<str>,
    pub t: TempState,
    pub reqs: Vec<Req>,
    /// True only for the seed `(p, owner(p), PD(i0), site reqs)`.
    pub seed: bool,
    /// Shortest link-path length to the seed (seed = 0).
    pub dist: usize,
    /// Range into `ConeArena::links`: this state's incoming links, deduplicated,
    /// in link rank (edge rank, which within one state is `sort_key` order,
    /// then callee state rank; [`finalize`]).
    pub links: std::ops::Range<usize>,
}

/// A link: "this state is reached from `callee_state` across `edge`"
/// (`edge` indexes `ConeArena::edges`; it is an out-edge of this state's
/// routine, and its `to` is `callee_state`'s routine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConeLink {
    pub callee_state: StateIx,
    pub edge: usize,
}

/// A stored state (ENG-104): [`ConeState`] as the arena keeps it, 24 B against 88. The
/// routine and the requirement list are indices into the arena's tables
/// ([`ConeArena::routine_of`], [`ConeArena::reqs_of`]); the links are the arena's
/// `link_off` range ([`ConeArena::links_of`]).
///
/// **Limits** (each checked where a state is stored: a workspace past one panics naming it,
/// never wraps; widen the field): producers, routines, states, links and edges at most
/// `u32::MAX` each; distance at most `u32::MAX`; distinct requirement lists at most 65,535
/// (`u16`). A large real workspace stays far below every one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaState {
    pub t: TempState,
    producer: u32,
    routine: u32,
    dist: u32,
    reqs: u16,
    /// True only for the seed `(p, owner(p), PD(i0), site reqs)`.
    pub seed: bool,
}

impl ArenaState {
    /// Index into `ConeArena::producers`.
    #[must_use]
    pub fn producer(&self) -> usize {
        self.producer as usize
    }
    /// Shortest link-path length to the seed (seed = 0).
    #[must_use]
    pub fn dist(&self) -> usize {
        self.dist as usize
    }
}

/// A stored link (ENG-104): [`ConeLink`] with 32-bit indices, 8 B against 16 (limits: see
/// [`ArenaState`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaLink {
    callee_state: u32,
    edge: u32,
}

impl ArenaLink {
    #[must_use]
    pub fn callee_state(&self) -> StateIx {
        self.callee_state as usize
    }
    /// Index into `ConeArena::edges`.
    #[must_use]
    pub fn edge(&self) -> usize {
        self.edge as usize
    }
}

/// `n` as a `u32` arena index, or a panic naming the limit this workspace passed.
fn index_u32(n: usize, what: &str) -> u32 {
    u32::try_from(n).unwrap_or_else(|_| {
        panic!(
            "producer-solve arena: {what} {n} exceeds the u32 limit ({}); this workspace is \
             larger than ArenaState/ArenaLink allow: widen the field (ENG-104)",
            u32::MAX
        )
    })
}

/// `n` as the `u16` requirement-list index, or a panic naming the limit this workspace passed.
fn reqs_index_u16(n: usize) -> u16 {
    u16::try_from(n).unwrap_or_else(|_| {
        panic!(
            "producer-solve arena: requirement list {n} exceeds the u16 limit ({} distinct \
             lists); this workspace is larger than ArenaState allows: widen `reqs` (ENG-104)",
            u16::MAX
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Producer {
    /// The owner's raw direct fact (PD temp state, `provenance == "direct"`).
    pub fact: Arc<CapabilityFact>,
    pub owner: Arc<str>,
    pub operation_id: String,
}

/// The whole solve, in cone ids, in canonical order (stage 1b, [`finalize`]):
/// producers, edges, states and links are each in rank order, a rank reads
/// only the solve's own (internal-id) identities, and every index is a
/// position in that order. The indices are storage, never identity: nothing
/// serializes them, and a projection (`snapshot::derive_pd_arena`) walks the
/// states in rank order. Two solves of one input are equal (`==`), index for
/// index: the canonical form leaves nothing to the order they were found in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConeArena {
    pub producers: Vec<Producer>,
    /// The states (ENG-104: compact, [`ArenaState`]); read a state's routine, requirements
    /// and links through [`Self::routine_of`], [`Self::reqs_of`] and [`Self::links_of`].
    pub states: Vec<ArenaState>,
    /// Every state's incoming links, deduplicated, in link rank (edge rank, which within
    /// one state is `sort_key` order, then callee state rank; [`finalize`]), state after
    /// state: state `i`'s are `links[link_off[i]..link_off[i + 1]]`.
    pub links: Vec<ArenaLink>,
    /// `states.len() + 1` offsets into `links` (ENG-104: one `u32` a state, not a `Range`).
    link_off: Vec<u32>,
    /// The internal routine ids the states name, indexed by `ArenaState::routine`.
    routines: Vec<Arc<str>>,
    /// The distinct requirement lists, indexed by `ArenaState::reqs`; index 0 is the empty
    /// list (few states of a real workspace have one, in few distinct lists).
    req_lists: Vec<Box<[Req]>>,
    /// The distinct typed edges the links cross, ONE copy each (D1.4: a link
    /// is an index, not a clone of the edge and its five strings).
    pub edges: Vec<TypedOutEdge>,
    /// Internal routine id → its states (seed included), in state order.
    pub by_routine: HashMap<Arc<str>, Vec<StateIx>>,
}

/// ENG-1303: who sends with one HTTP call whose method a parameter chooses ([`ConeArena::sends`]).
#[derive(Debug, Clone)]
pub struct Sends<N> {
    /// Each routine that does: whether only possibly, and its states.
    pub callers: BTreeMap<N, (bool, Vec<StateIx>)>,
    /// Each state's ways on to the call.
    pub on: BTreeMap<StateIx, Vec<SendStep<N>>>,
}

/// A call on a way to such an HTTP call.
#[derive(Debug, Clone)]
pub struct SendStep<N> {
    pub callsite: Option<String>,
    /// The routine it calls, and that routine's state.
    pub to: N,
    pub state: StateIx,
    /// Whether it lies on a shortest way. A state of the HTTP call's own procedure has no such step.
    pub nearer: bool,
}

impl<N> Default for Sends<N> {
    fn default() -> Self {
        Sends {
            callers: BTreeMap::new(),
            on: BTreeMap::new(),
        }
    }
}

/// A solve's producers and working states before [`finalize`] stores them (ENG-104).
struct WorkArena<'n> {
    producers: Vec<Producer>,
    states: Vec<WorkState<'n>>,
    /// Every state's incoming links, state after state ([`Self::links_of`]), each index a
    /// position in this solve's own tables until [`finalize`] ranks it.
    links: Vec<ArenaLink>,
}

/// A state while solving, 48 B and no heap block of its own but a guarded one's `reqs`: a
/// [`ConeState`] with its routine borrowed from the solve's interned names. The indices have
/// [`ArenaState`]'s limits and are checked as they are made.
struct WorkState<'n> {
    routine: &'n Arc<str>,
    reqs: Box<[Req]>,
    t: TempState,
    producer: u32,
    dist: u32,
    /// Where its links end; they start where the state before it ends.
    links_end: u32,
    seed: bool,
}

impl WorkArena<'_> {
    fn links_of(&self, ix: usize) -> &[ArenaLink] {
        let start = ix.checked_sub(1).map_or(0, |b| self.states[b].links_end);
        &self.links[start as usize..self.states[ix].links_end as usize]
    }

    /// The states and links as [`Walk::Serial`] keeps them.
    #[cfg(test)]
    fn loose(&self) -> (Vec<ConeState>, Vec<Vec<ConeLink>>) {
        let states = self.states.iter().map(|s| ConeState {
            producer: s.producer as usize,
            routine: Arc::clone(s.routine),
            t: s.t.clone(),
            reqs: s.reqs.to_vec(),
            seed: s.seed,
            dist: s.dist as usize,
            links: 0..0,
        });
        let links = (0..self.states.len()).map(|ix| {
            let link = |l: &ArenaLink| ConeLink {
                callee_state: l.callee_state(),
                edge: l.edge(),
            };
            self.links_of(ix).iter().map(link).collect()
        });
        (states.collect(), links.collect())
    }
}

/// What [`ConeArena::push_state`] interns while an arena is built: each routine's and each
/// requirement list's index (by the routine `Arc`'s address; lists by value).
#[derive(Default)]
struct ArenaInterner {
    routines: HashMap<usize, u32>,
    reqs: HashMap<Vec<Req>, u16>,
}

impl ConeArena {
    /// The arena's parts for a byte census (`tools/census-probe resident`), every field
    /// named so a new one does not compile here unplaced. Read-only otherwise.
    #[doc(hidden)]
    pub fn into_census_parts(self) -> Vec<(&'static str, Box<dyn std::any::Any>)> {
        let ConeArena {
            producers,
            states,
            links,
            link_off,
            routines,
            req_lists,
            edges,
            by_routine,
        } = self;
        vec![
            ("fold.pd.by_routine", Box::new(by_routine)),
            ("fold.pd.links", Box::new(links)),
            ("fold.pd.link_off", Box::new(link_off)),
            ("fold.pd.states", Box::new(states)),
            (
                "fold.pd.routines+req_lists",
                Box::new((routines, req_lists)),
            ),
            ("fold.pd.edges", Box::new(edges)),
            ("fold.pd.producers", Box::new(producers)),
        ]
    }

    /// State `ix`'s internal routine id.
    #[must_use]
    pub fn routine_of(&self, ix: StateIx) -> &Arc<str> {
        &self.routines[self.states[ix].routine as usize]
    }
    /// Whether state `ix` is a table operation's. An HTTP call's (ENG-1303) say nothing of a temporary
    /// record, so the snapshot's arena, which does, leaves them out: digest finds the call's path as
    /// for any other fact.
    pub(crate) fn is_table(&self, ix: StateIx) -> bool {
        method_choice(&self.producers[self.states[ix].producer()].fact).is_none()
    }

    /// ENG-1303: per HTTP call whose method a parameter chooses (its call site), each of `subjects`
    /// (every routine with `None`) that sends with it, named by `name`, and how it gets there.
    pub(crate) fn sends<N: Ord>(
        &self,
        subjects: Option<&std::collections::BTreeSet<String>>,
        name: impl Fn(&Arc<str>) -> N,
    ) -> BTreeMap<String, Sends<N>> {
        let chosen = |p: &&Producer| method_choice(&p.fact).is_some();
        let mut out: BTreeMap<String, Sends<N>> = (self.producers.iter().filter(chosen))
            .map(|p| (p.operation_id.clone(), Sends::default()))
            .collect();
        if out.is_empty() {
            return out;
        }
        let mut open: Vec<StateIx> = match subjects {
            None => (0..self.states.len()).collect(),
            Some(ids) => (ids.iter())
                .filter_map(|id| self.by_routine.get(id.as_str()))
                .flatten()
                .copied()
                .collect(),
        };
        open.retain(|&ix| !self.is_table(ix));
        for &ix in &open {
            let state = &self.states[ix];
            let possible = state.t != TempState::Known(true);
            let call = &self.producers[state.producer()].operation_id;
            let sends = out.get_mut(call).expect("every such producer has an entry");
            let caller = (sends.callers.entry(name(self.routine_of(ix))))
                .or_insert_with(|| (true, Vec::new()));
            caller.0 &= possible;
            caller.1.push(ix);
        }
        while let Some(ix) = open.pop() {
            let state = &self.states[ix];
            let call = &self.producers[state.producer()].operation_id;
            let sends = out.get_mut(call).expect("every such producer has an entry");
            if sends.on.contains_key(&ix) {
                continue;
            }
            let steps = (self.links_of(ix).iter())
                .map(|l| {
                    let next = l.callee_state();
                    open.push(next);
                    SendStep {
                        callsite: self.edges[l.edge()].callsite.clone(),
                        to: name(self.routine_of(next)),
                        state: next,
                        nearer: self.states[next].dist() < state.dist(),
                    }
                })
                .collect();
            sends.on.insert(ix, steps);
        }
        out
    }

    /// State `ix`'s requirements (empty for an unguarded state).
    #[must_use]
    pub fn reqs_of(&self, ix: StateIx) -> &[Req] {
        &self.req_lists[self.states[ix].reqs as usize]
    }
    /// State `ix`'s incoming links, in link rank.
    #[must_use]
    pub fn links_of(&self, ix: StateIx) -> &[ArenaLink] {
        &self.links[self.link_off[ix] as usize..self.link_off[ix + 1] as usize]
    }

    /// An arena from literal parts, every state stored the way [`finalize`] stores it (a
    /// test's fixture; the indices are taken as given).
    #[cfg(test)]
    pub(crate) fn from_parts(
        producers: Vec<Producer>,
        states: Vec<(ConeState, Vec<ConeLink>)>,
        edges: Vec<TypedOutEdge>,
        by_routine: HashMap<Arc<str>, Vec<StateIx>>,
    ) -> Self {
        let mut arena = ConeArena {
            producers,
            edges,
            by_routine,
            ..Default::default()
        };
        let mut interner = ArenaInterner::default();
        for (st, links) in states {
            arena.push_state(st, links, &mut interner);
        }
        arena
    }

    /// Store `st` (its `producer` already a rank) and its `links` (already ranked, sorted and
    /// deduplicated) as the next state, every index through a checked conversion (ENG-104).
    fn push_state(
        &mut self,
        st: ConeState,
        links: impl IntoIterator<Item = ConeLink>,
        interner: &mut ArenaInterner,
    ) -> StateIx {
        if self.link_off.is_empty() {
            self.link_off.push(0);
            self.req_lists.push(Box::default());
        }
        for l in links {
            self.links.push(ArenaLink {
                callee_state: index_u32(l.callee_state, "state index"),
                edge: index_u32(l.edge, "edge index"),
            });
        }
        self.link_off
            .push(index_u32(self.links.len(), "link count"));
        let routine = *interner
            .routines
            .entry(Arc::as_ptr(&st.routine) as *const u8 as usize)
            .or_insert_with(|| {
                self.routines.push(Arc::clone(&st.routine));
                index_u32(self.routines.len() - 1, "routine count")
            });
        let reqs = if st.reqs.is_empty() {
            0
        } else {
            *interner.reqs.entry(st.reqs.clone()).or_insert_with(|| {
                self.req_lists.push(st.reqs.into_boxed_slice());
                reqs_index_u16(self.req_lists.len() - 1)
            })
        };
        self.states.push(ArenaState {
            t: st.t,
            producer: index_u32(st.producer, "producer index"),
            routine,
            dist: index_u32(st.dist, "distance"),
            reqs,
            seed: st.seed,
        });
        index_u32(self.states.len(), "state count");
        self.states.len() - 1
    }

    /// The arena as text with every index replaced by the identity it points
    /// at: one line per producer, edge and state in storage order, then one
    /// line per routine of `by_routine`, routines sorted. A state is named by
    /// its solve key `(producer, routine, t, reqs)`, an edge by
    /// `from|sort_key`, so two arenas that differ only in numbering give the
    /// same lines up to their order. `aldump --snapshot-memory --pd-dump`
    /// writes it, so a change to the solve's order can be checked against the
    /// one before it as a pure reordering.
    pub fn logical_lines(&self) -> Vec<String> {
        // An edge's `from` is the routine of every state whose link crosses it.
        let mut edge_from: Vec<&str> = vec![""; self.edges.len()];
        for ix in 0..self.states.len() {
            for l in self.links_of(ix) {
                edge_from[l.edge()] = self.routine_of(ix);
            }
        }
        let edge = |e: usize| format!("{}|{}", edge_from[e], self.edges[e].sort_key);
        let state = |ix: StateIx| {
            let s = &self.states[ix];
            let p = &self.producers[s.producer()];
            format!(
                "{}|{} @{} t={:?} reqs={:?}",
                p.owner,
                p.operation_id,
                self.routine_of(ix),
                s.t,
                self.reqs_of(ix)
            )
        };
        let mut out = Vec::with_capacity(
            self.producers.len() + self.edges.len() + self.states.len() + self.by_routine.len(),
        );
        for p in &self.producers {
            out.push(format!("producer {}|{}", p.owner, p.operation_id));
        }
        for e in 0..self.edges.len() {
            out.push(format!("edge {}", edge(e)));
        }
        for (ix, s) in self.states.iter().enumerate() {
            let links: Vec<String> = self
                .links_of(ix)
                .iter()
                .map(|l| format!("{} <- {}", edge(l.edge()), state(l.callee_state())))
                .collect();
            let first_hop = self
                .links_of(ix)
                .iter()
                .find(|l| !s.seed && self.states[l.callee_state()].dist() + 1 == s.dist())
                .map_or_else(|| "-".to_string(), |l| edge(l.edge()));
            out.push(format!(
                "state {} seed={} dist={} first_hop={} links=[{}]",
                state(ix),
                s.seed,
                s.dist(),
                first_hop,
                links.join("; ")
            ));
        }
        let mut routines: Vec<&Arc<str>> = self.by_routine.keys().collect();
        routines.sort();
        for r in routines {
            let states: Vec<String> = self.by_routine[r].iter().map(|&s| state(s)).collect();
            out.push(format!("routine {r}: [{}]", states.join("; ")));
        }
        out
    }
}

/// D1.3: one non-seed state placed at its routine for uses (a) and (b). Its
/// guard requirements are its state's (`ConeState::reqs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEntry<'g> {
    /// The spec's D1.3 tuple names it, and it is the entry's only way back to
    /// its state's `reqs` (the tuple's `reqs` live there, not in a copy). No
    /// walk reads guards from an entry today: a guarded entry is folded as
    /// present, the sound direction.
    pub state: StateIx,
    /// The producer's raw fact with `temp_state = t` and
    /// `witness_operation_id` = the producer's op. One `Arc` per
    /// `(producer, t)`, shared by every state with that pair.
    pub rep: Arc<CapabilityFact>,
    pub dist: usize,
    /// The edge of this state's shortest link (an out-edge of its routine),
    /// borrowed from the solved graph.
    pub first_hop: &'g TypedOutEdge,
}

pub type ResolvedByRoutine<'g> = HashMap<Arc<str>, Vec<ResolvedEntry<'g>>>;

/// The representatives [`resolved_entries_of`] builds, one `Arc` per
/// `(producer, t)`, shared across the routines of one emission.
pub(crate) type EntryReps = HashMap<(usize, TempState), Arc<CapabilityFact>>;

/// `routine`'s own entries read back from a finalized `arena`: the list the
/// solve that built it handed the composition for `routine`
/// ([`ResolvedByRoutine`], [`finalize`]), with each first hop borrowed from
/// the arena's edge table instead of the solved graph (equal edges). The
/// same rule as `finalize`: every non-seed state of the routine, in state
/// order, its first hop the edge of its lowest-ranked link to a state at
/// `dist - 1`, its rep the producer's fact at the state's temp state. A
/// resident fold's on-demand raw emission reads it (plan 2026-11-03 L6).
pub(crate) fn resolved_entries_of<'a>(
    arena: &'a ConeArena,
    routine: &str,
    reps: &mut EntryReps,
) -> Vec<ResolvedEntry<'a>> {
    let Some(states) = arena.by_routine.get(routine) else {
        return Vec::new();
    };
    states
        .iter()
        .filter_map(|&ix| {
            let s = &arena.states[ix];
            if s.seed {
                return None;
            }
            let hop = arena
                .links_of(ix)
                .iter()
                .find(|l| arena.states[l.callee_state()].dist() + 1 == s.dist())
                .expect("a non-seed state has a shortest link")
                .edge();
            let rep = reps
                .entry((s.producer(), s.t.clone()))
                .or_insert_with(|| Arc::new(rep_for(&arena.producers[s.producer()].fact, &s.t)));
            Some(ResolvedEntry {
                state: ix,
                rep: Arc::clone(rep),
                dist: s.dist(),
                first_hop: &arena.edges[hop],
            })
        })
        .collect()
}

/// ENG-1370: `own` (the entries of one routine) once per kind of first step (`capability.via`): each
/// entry's nearest link of that kind, not only its shortest one. A step may lead back through the
/// routine itself, since that is a way too.
pub(crate) fn entries_by_way<'a>(
    arena: &'a ConeArena,
    own: &[ResolvedEntry<'_>],
) -> Vec<ResolvedEntry<'a>> {
    let mut out = Vec::new();
    for e in own {
        let mut ways: BTreeMap<&'static str, (usize, &'a TypedOutEdge)> = BTreeMap::new();
        for l in arena.links_of(e.state) {
            let edge = &arena.edges[l.edge()];
            let dist = arena.states[l.callee_state()].dist() + 1;
            let way = super::capability_cone::capability_via_for_edge_kind(&edge.kind);
            // The links are in edge rank: at equal distance the first one stays, as in `finalize`.
            let nearest = ways.entry(way).or_insert((dist, edge));
            if dist < nearest.0 {
                *nearest = (dist, edge);
            }
        }
        out.extend(ways.into_values().map(|(dist, first_hop)| ResolvedEntry {
            state: e.state,
            rep: Arc::clone(&e.rep),
            dist,
            first_hop,
        }));
    }
    out
}

/// Publisher → subscriber: an event-dispatch edge whose both ends are known.
/// The subscriber's parameters are the publisher's, by name (engine-switch S8).
fn event_pair<'r>(
    edge: &TypedOutEdge,
    caller: Option<&'r ModelRoutine>,
    callee: Option<&'r ModelRoutine>,
) -> Option<(&'r ModelRoutine, &'r ModelRoutine)> {
    match (edge.kind.as_str(), caller, callee) {
        ("event-dispatch", Some(publisher), Some(subscriber)) => Some((publisher, subscriber)),
        _ => None,
    }
}

/// Where an edge binds the callee's parameters in the caller's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundSite<'e> {
    /// A call site id: bindings keyed by the callee's parameter index.
    Call(&'e str),
    /// The record operation that fires an `implicit-trigger` edge
    /// (`TypedOutEdge::operation_id`): it binds only the trigger's `Rec`.
    Op(&'e str),
}

/// The bound site of an edge, the same allowlist as `substitute_pd_temp_state`
/// (`summary_runner.rs`: `direct | method | implicit-trigger`):
/// - `direct-call` / `variable-typed-call` (the typed twins of `direct` /
///   `method`) bind at their call site;
/// - `implicit-trigger` (#96 D3.3) binds at the record operation that fires the
///   trigger. A table trigger's implicit `Rec` is `PD(RECEIVER_PARAM_INDEX)`, and
///   the record it runs on is that op's receiver.
///
/// Keep the two in step. That one also has `interface`, which only [`cross_edge`] binds here.
fn bound_site<'e, 'r>(
    edge: &'e TypedOutEdge,
    caller: Option<&'r ModelRoutine>,
) -> Option<(BoundSite<'e>, &'r ModelRoutine)> {
    let caller = caller?;
    let site = match edge.kind.as_str() {
        "direct-call" | "variable-typed-call" => BoundSite::Call(edge.callsite.as_deref()?),
        "implicit-trigger" => BoundSite::Op(edge.operation_id.as_deref()?),
        _ => return None,
    };
    Some((site, caller))
}

/// The guard step shared by [`cross_edge`] and `capability_cone::substitute_entry`:
/// carry callee-frame `reqs` across `edge` into the caller's frame
/// ([`across_edge`] on call edges, the by-name re-anchor on event edges;
/// `implicit-trigger` edges, explicitly, and any other edge kind drop them),
/// then `conjoin` with `edge_reqs`, the
/// requirements under which the caller makes this call. `None`: a
/// contradiction, so the fact cannot happen through this edge.
pub(crate) fn carry_reqs(
    reqs: &[Req],
    edge: &TypedOutEdge,
    caller: Option<&ModelRoutine>,
    callee: Option<&ModelRoutine>,
    caller_frame: Option<&FrameGuards>,
    edge_reqs: &[Req],
) -> Option<Vec<Req>> {
    let mut out: Vec<Req> = Vec::new();
    if let Some((publisher, subscriber)) = event_pair(edge, caller, callee) {
        // A subscriber's guard re-anchors on the same-named publisher
        // parameter, when that one is a usable guard there.
        for &(j, v) in reqs {
            let mapped = event_publisher_param(publisher, subscriber, j)
                .map(|pp| pp.index)
                .filter(|i| caller_frame.is_some_and(|f| f.usable.contains(i)));
            if let Some(i) = mapped {
                out = conjoin(&out, &[(i, v)])?;
            }
        }
    } else if let Some((site, caller)) = bound_site(edge, caller) {
        match site {
            BoundSite::Call(cs) => {
                if let Some(cs) = caller.call_sites.iter().find(|c| c.id == cs) {
                    out = across_edge(reqs, cs, caller_frame)?;
                }
            }
            // A trigger has no argument list for a guard to re-anchor on, so
            // its guards are dropped (#96 non-goal, OUTSTANDING:123): fewer
            // requirements is the sound over-approximation.
            BoundSite::Op(_) => {}
        }
    }
    conjoin(&out, edge_reqs)
}

/// D1.2 transition over typed edge `caller → callee`. The temp map applies to
/// PD only: `pd_temp_state_at_callsite` on `direct-call` /
/// `variable-typed-call` / `interface-dispatch`, `trigger_receiver_temp_state` on `implicit-trigger`
/// (the firing op's own temp state, the rule L4 applies), `event_param_temp_state`
/// on `event-dispatch`, `Unknown` on any other kind. A known or unknown `t`
/// transfers unchanged; `reqs` go through [`carry_reqs`]. `None`: the
/// transition is contradicted.
pub(crate) fn cross_edge(
    t: &TempState,
    reqs: &[Req],
    edge: &TypedOutEdge,
    caller: Option<&ModelRoutine>,
    callee: Option<&ModelRoutine>,
    caller_frame: Option<&FrameGuards>,
    edge_reqs: &[Req],
) -> Option<(TempState, Vec<Req>)> {
    let t = match t {
        TempState::ParameterDependent(i) => {
            match (event_pair(edge, caller, callee), bound_site(edge, caller)) {
                (Some((publisher, subscriber)), _) => {
                    event_param_temp_state(publisher, subscriber, *i)
                }
                (None, Some((BoundSite::Call(cs), caller))) => {
                    pd_temp_state_at_callsite(caller, cs, *i)
                }
                (None, Some((BoundSite::Op(op), caller))) => {
                    trigger_receiver_temp_state(caller, op, *i)
                }
                // F1: a table-event edge binds the subscriber's record
                // parameters to the raising op's record.
                (None, None) if edge.kind == "table-event" => {
                    match (caller, edge.operation_id.as_deref()) {
                        (Some(caller), Some(op)) => {
                            crate::engine::l4::summary_runner::table_event_param_temp_state(
                                caller, op, callee, *i,
                            )
                        }
                        _ => TempState::Unknown,
                    }
                }
                // ENG-1026: an implementation has the interface's parameters in their places. Its
                // guards stay dropped ([`carry_reqs`]).
                (None, None) if edge.kind == "interface-dispatch" => {
                    match (caller, edge.callsite.as_deref()) {
                        (Some(caller), Some(cs)) => pd_temp_state_at_callsite(caller, cs, *i),
                        _ => TempState::Unknown,
                    }
                }
                _ => TempState::Unknown,
            }
        }
        other => other.clone(),
    };
    let reqs = carry_reqs(reqs, edge, caller, callee, caller_frame, edge_reqs)?;
    Some((t, reqs))
}

/// [`cross_edge`] for a state of `producer` over the incoming edge `ie`. ENG-1303: an HTTP call whose
/// method a parameter chooses goes by what the caller passes, `t` saying how it sends there.
fn cross_producer(
    producer: &CapabilityFact,
    t: &TempState,
    reqs: &[Req],
    ie: &InEdge<'_, '_>,
    callee: Option<&ModelRoutine>,
) -> Option<(TempState, Vec<Req>)> {
    match method_choice(producer) {
        Some(choice) => {
            let t = choice.cross(t, ie.from, ie.e)?;
            let reqs = carry_reqs(reqs, ie.e, ie.caller, callee, ie.frame, ie.edge_reqs)?;
            Some((t, reqs))
        }
        None => cross_edge(t, reqs, ie.e, ie.caller, callee, ie.frame, ie.edge_reqs),
    }
}

/// The producer's raw fact as a routine sees it where its state is `t`.
fn rep_for(fact: &CapabilityFact, t: &TempState) -> CapabilityFact {
    let mut rep = fact.clone();
    match &mut rep.extra {
        Some(CapabilityExtra::Table { temp_state, .. }) => *temp_state = Some(t.to_p()),
        Some(CapabilityExtra::Http {
            possible, chosen, ..
        }) => {
            *possible = *t != TempState::Known(true);
            *chosen = None;
        }
        _ => {}
    }
    rep
}

/// Producer rank (stage 1b): `(owner internal id, operation id)`, the
/// producer's identity (`compose_inherited_cones` makes one producer per pair).
/// Operation ids compare by [`op_id_cmp`].
fn producer_cmp(a: &Producer, b: &Producer) -> std::cmp::Ordering {
    a.owner
        .cmp(&b.owner)
        .then_with(|| op_id_cmp(&a.operation_id, &b.operation_id))
}

/// Operation ids (`"{routine}/opN"`) in source order: the routine part as a
/// string, then the ordinal `N` as a number, then the whole id as a string
/// (so the order stays total for an id of any other shape). As strings,
/// `…/op10` sorts before `…/op8`; the solve's producers came in source order
/// before stage 1b (`direct_raw` order), so on CDO a string order changed the
/// winner of many equal-candidate ties among a routine's own entries
/// (`capability_cone::candidate_wins` keeps the first), for no reason but the
/// digit count. The ordinal keeps today's winner.
fn op_id_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn split(id: &str) -> Option<(&str, u64)> {
        let (routine, n) = id.rsplit_once("/op")?;
        Some((routine, n.parse().ok()?))
    }
    match (split(a), split(b)) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.cmp(b)),
        _ => a.cmp(b),
    }
}

/// Edge rank (stage 1b): the whole `TypedOutEdge` identity in internal ids,
/// `from` included (an arena edge does not store it). `from` and `sort_key`
/// lead, so the links of one state (all out-edges of its routine) are in
/// `sort_key` order: the order the first hop has always been picked in, and
/// the tie-break [`super::capability_cone`]'s `candidate_wins` applies to a
/// first hop. The remaining fields make the rank total even where two
/// distinct edges would print one `sort_key`.
fn edge_cmp(a: (&str, &TypedOutEdge), b: (&str, &TypedOutEdge)) -> std::cmp::Ordering {
    let ((af, a), (bf, b)) = (a, b);
    af.cmp(bf)
        .then_with(|| a.sort_key.cmp(&b.sort_key))
        .then_with(|| a.kind.cmp(&b.kind))
        .then_with(|| a.to.cmp(&b.to))
        .then_with(|| a.callsite.cmp(&b.callsite))
        .then_with(|| a.event_id.cmp(&b.event_id))
        .then_with(|| a.operation_id.cmp(&b.operation_id))
}

/// The reps of one solve: one `Arc` per `(producer, t)`.
type Reps = HashMap<(usize, TempState), Arc<CapabilityFact>>;

/// Stage 1b: the canonical arena. The solve discovers states, edges and links
/// in an order that follows its inputs (producer order, the graph's hash-map
/// order, discovery); this pass puts all of them in RANK order, which reads
/// only the solve's own identities, and remaps every index:
/// - producers by [`producer_cmp`];
/// - edges by [`edge_cmp`], two edges with one identity becoming one;
/// - states by `(producer rank, dist, routine internal id, t, reqs)`, total
///   because `(producer, routine, t, reqs)` is the solve's state key and
///   `dist` is the shortest distance (a function of the key). Internal ids,
///   never stable ids: two routines with one stable id stay two states;
/// - each state's links by `(edge rank, callee state rank)`, deduplicated;
/// - `by_routine` and the resolved entries in state rank, each entry's first
///   hop its lowest-ranked link to a state at `dist - 1`.
///
/// The one place the order is visible downstream: of a routine's own entries
/// that tie under `capability_cone`'s `candidate_wins` (one fact key, one
/// `dist`, one first-hop `sort_key`), the cone keeps the first. Before stage
/// 1b that was the first discovered; now it is the lowest producer rank, then
/// the most precise `t` (`Known < ParameterDependent < Unknown`). Measured on
/// a large workspace: ranking the last tie by discovery instead of `(t, reqs)`
/// reproduces every snapshot section byte for byte, and `(t, reqs)` changes
/// very few tie groups' winners, nearly all to a state with the same rep (no
/// output moves), the rest from `Unknown` to `Known(false)` of the same producer.
///
/// The indices of the result are positions in that order and nothing else:
/// no index from discovery survives. `first_hop` borrows the graph's edge; of
/// two graph edges with one identity it borrows either (equal in every field,
/// so nothing reads the difference). Every rank key is total, so the unstable
/// sorts below give one result whatever their input order.
///
/// `names` is the solve's interner: every state's `routine` is one of its
/// `Arc`s, so a routine's rank is looked up by pointer and the sort of all
/// states compares integers, not 80-byte ids.
fn finalize<'g>(
    mut work: WorkArena<'_>,
    edges: Vec<(&'g str, &'g TypedOutEdge)>,
    names: &HashSet<Arc<str>>,
) -> (ConeArena, ResolvedByRoutine<'g>, Reps) {
    use std::cmp::Ordering;
    /// `rank[old] = new` for a permutation `order` (`order[new] = old`).
    fn ranks(order: &[u32]) -> Vec<u32> {
        let mut rank = vec![0; order.len()];
        for (new, &old) in (0..).zip(order) {
            rank[old as usize] = new;
        }
        rank
    }
    let producers = std::mem::take(&mut work.producers);

    // The two halves the plan (2026-11-03 L1) measures apart: the ranking
    // sorts, then the one build pass over the ranked states.
    let sort_span = crate::engine::perf_trace::span("cone", "pd.finalize.sort");
    let by_identity = |a: u32, b: u32| producer_cmp(&producers[a as usize], &producers[b as usize]);
    let mut p_order: Vec<u32> = (0..index_u32(producers.len(), "producer count")).collect();
    p_order.sort_unstable_by(|&a, &b| by_identity(a, b));
    debug_assert!(
        p_order
            .windows(2)
            .all(|w| by_identity(w[0], w[1]) != Ordering::Equal),
        "two producers share an identity"
    );
    // The solve hands each graph edge over once (plan 2026-11-03 L2: the
    // concatenation of the per-producer solves dedups their edges by
    // address). Two graph edges with one identity (two addresses) are
    // allowed and become one below; one address twice is a dropped dedup,
    // which the identity merge would hide.
    debug_assert!(
        {
            let mut seen: HashSet<*const TypedOutEdge> = HashSet::with_capacity(edges.len());
            edges
                .iter()
                .all(|&(_, e)| seen.insert(std::ptr::from_ref(e)))
        },
        "one graph edge is in the solve's edge table twice"
    );
    let p_rank = ranks(&p_order);

    // Every sort key below is total, so a parallel sort orders as the serial
    // one does (plan 2026-11-03 L2; of edges with one identity either may
    // come first, as before).
    use rayon::prelude::*;
    let mut e_order: Vec<usize> = (0..edges.len()).collect();
    e_order.par_sort_unstable_by(|&a, &b| edge_cmp(edges[a], edges[b]));
    let mut e_rank = vec![0; edges.len()];
    let mut canon_edges: Vec<&'g TypedOutEdge> = Vec::with_capacity(edges.len());
    for (i, &old) in e_order.iter().enumerate() {
        if i == 0 || edge_cmp(edges[e_order[i - 1]], edges[old]) != Ordering::Equal {
            canon_edges.push(edges[old].1);
        }
        e_rank[old] = canon_edges.len() - 1;
    }

    // Routine rank: internal ids in string order, keyed by the interned `Arc`.
    let mut sorted_names: Vec<&Arc<str>> = names.iter().collect();
    sorted_names.par_sort_unstable();
    // By address (as an integer, so the workers below may share the map).
    let r_rank: crate::fxhash::FxHashMap<usize, u32> = sorted_names
        .iter()
        .enumerate()
        .map(|(rank, a)| (a.as_ptr() as usize, index_u32(rank, "routine count")))
        .collect();
    drop(sorted_names);
    // `(producer rank, dist, routine rank)` per state, then `(t, reqs)`.
    let states = &work.states;
    let head: Vec<(u32, u32, u32)> = states
        .par_iter()
        .map(|s| {
            let r = *r_rank
                .get(&(s.routine.as_ptr() as usize))
                .expect("a state's routine is interned");
            (p_rank[s.producer as usize], s.dist, r)
        })
        .collect();
    drop(r_rank);
    let mut s_order: Vec<u32> = (0..index_u32(states.len(), "state count")).collect();
    s_order.par_sort_unstable_by(|&a, &b| {
        let (a, b) = (a as usize, b as usize);
        let (x, y) = (&states[a], &states[b]);
        head[a]
            .cmp(&head[b])
            .then_with(|| x.t.cmp(&y.t))
            .then_with(|| x.reqs.cmp(&y.reqs))
    });
    drop(head);
    let s_rank = ranks(&s_order);
    drop(sort_span);
    let _build_span = crate::engine::perf_trace::span("cone", "pd.finalize.build");

    let mut producers: Vec<Option<Producer>> = producers.into_iter().map(Some).collect();
    let mut arena = ConeArena {
        producers: p_order
            .iter()
            .map(|&old| producers[old as usize].take().expect("a permutation"))
            .collect(),
        states: Vec::with_capacity(work.states.len()),
        links: Vec::with_capacity(work.links.len()),
        link_off: Vec::with_capacity(work.states.len() + 1),
        routines: Vec::new(),
        req_lists: Vec::new(),
        edges: canon_edges.iter().map(|&e| e.clone()).collect(),
        by_routine: HashMap::new(),
    };
    let mut interner = ArenaInterner::default();
    // The state's links remapped to ranks, sorted and deduplicated.
    let mut links: Vec<ConeLink> = Vec::new();
    for &old in &s_order {
        let old = old as usize;
        links.extend(work.links_of(old).iter().map(|l| ConeLink {
            callee_state: s_rank[l.callee_state()] as usize,
            edge: e_rank[l.edge()],
        }));
        links.sort_unstable_by_key(|l| (l.edge, l.callee_state));
        links.dedup();
        let st = &mut work.states[old];
        let st = ConeState {
            producer: p_rank[st.producer as usize] as usize,
            routine: Arc::clone(st.routine),
            t: st.t.clone(),
            reqs: std::mem::take(&mut st.reqs).into_vec(),
            seed: st.seed,
            dist: st.dist as usize,
            links: 0..0,
        };
        arena.push_state(st, links.drain(..), &mut interner);
    }
    drop((work, s_order, s_rank, interner));

    // `by_routine` and the resolved entries per routine index first (not a
    // string hash per state), keyed by the interned name at the end.
    let mut by_ix: Vec<Vec<StateIx>> = vec![Vec::new(); arena.routines.len()];
    for (ix, s) in arena.states.iter().enumerate() {
        by_ix[s.routine as usize].push(ix);
    }
    // Each non-seed state's first hop: its lowest-ranked link to a state at
    // `dist - 1`, found in parallel (a read of the placed arena).
    let first_hops: Vec<Option<u32>> = (0..arena.states.len())
        .into_par_iter()
        .map(|ix| {
            let s = &arena.states[ix];
            (!s.seed).then(|| {
                arena
                    .links_of(ix)
                    .iter()
                    .find(|l| arena.states[l.callee_state()].dist() + 1 == s.dist())
                    .expect("a non-seed state has a shortest link")
                    .edge
            })
        })
        .collect();
    let mut reps: Reps = HashMap::new();
    // At most one entry a state.
    let mut resolved_by_ix: Vec<Vec<ResolvedEntry<'g>>> =
        by_ix.iter().map(|v| Vec::with_capacity(v.len())).collect();
    for (ix, (s, hop)) in arena.states.iter().zip(first_hops).enumerate() {
        let Some(hop) = hop else { continue };
        let rep = reps
            .entry((s.producer(), s.t.clone()))
            .or_insert_with(|| Arc::new(rep_for(&arena.producers[s.producer()].fact, &s.t)));
        resolved_by_ix[s.routine as usize].push(ResolvedEntry {
            state: ix,
            rep: Arc::clone(rep),
            dist: s.dist(),
            first_hop: canon_edges[hop as usize],
        });
    }
    fn keyed<T>(by: Vec<Vec<T>>, names: &[Arc<str>]) -> HashMap<Arc<str>, Vec<T>> {
        by.into_iter()
            .zip(names)
            .filter(|(v, _)| !v.is_empty())
            .map(|(v, name)| (Arc::clone(name), v))
            .collect()
    }
    arena.by_routine = keyed(by_ix, &arena.routines);
    let resolved: ResolvedByRoutine<'g> = keyed(resolved_by_ix, &arena.routines);
    (arena, resolved, reps)
}

/// [`finalize`] as it was before plan 2026-11-03 L2 (serial sorts, one
/// serial build pass, `by_routine` and the entries keyed per state), the
/// oracle [`Walk::Serial`] finalizes with, so [`test_serial`] checks the
/// whole pre-L2 solve against the parallel one.
#[cfg(test)]
fn finalize_serial<'g>(
    producers: Vec<Producer>,
    states: Vec<ConeState>,
    raw_links: Vec<Vec<ConeLink>>,
    edges: Vec<(&'g str, &'g TypedOutEdge)>,
    names: &HashSet<Arc<str>>,
) -> (ConeArena, ResolvedByRoutine<'g>, Reps) {
    use std::cmp::Ordering;
    fn ranks(order: &[usize]) -> Vec<usize> {
        let mut rank = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            rank[old] = new;
        }
        rank
    }
    let mut p_order: Vec<usize> = (0..producers.len()).collect();
    p_order.sort_unstable_by(|&a, &b| producer_cmp(&producers[a], &producers[b]));
    let p_rank = ranks(&p_order);

    let mut e_order: Vec<usize> = (0..edges.len()).collect();
    e_order.sort_unstable_by(|&a, &b| edge_cmp(edges[a], edges[b]));
    let mut e_rank = vec![0; edges.len()];
    let mut canon_edges: Vec<&'g TypedOutEdge> = Vec::with_capacity(edges.len());
    for (i, &old) in e_order.iter().enumerate() {
        if i == 0 || edge_cmp(edges[e_order[i - 1]], edges[old]) != Ordering::Equal {
            canon_edges.push(edges[old].1);
        }
        e_rank[old] = canon_edges.len() - 1;
    }

    let mut sorted_names: Vec<&Arc<str>> = names.iter().collect();
    sorted_names.sort_unstable();
    let r_rank: HashMap<*const u8, usize> = sorted_names
        .iter()
        .enumerate()
        .map(|(rank, a)| (a.as_ptr(), rank))
        .collect();
    drop(sorted_names);
    let head: Vec<(usize, usize, usize)> = states
        .iter()
        .map(|s| {
            let r = *r_rank
                .get(&s.routine.as_ptr())
                .expect("a state's routine is interned");
            (p_rank[s.producer], s.dist, r)
        })
        .collect();
    drop(r_rank);
    let mut s_order: Vec<StateIx> = (0..states.len()).collect();
    s_order.sort_unstable_by(|&a, &b| {
        let (x, y) = (&states[a], &states[b]);
        head[a]
            .cmp(&head[b])
            .then_with(|| x.t.cmp(&y.t))
            .then_with(|| x.reqs.cmp(&y.reqs))
    });
    drop(head);
    let s_rank = ranks(&s_order);

    let mut producers: Vec<Option<Producer>> = producers.into_iter().map(Some).collect();
    let mut states: Vec<Option<ConeState>> = states.into_iter().map(Some).collect();
    let mut raw_links = raw_links;
    let mut arena = ConeArena {
        producers: p_order
            .iter()
            .map(|&old| producers[old].take().expect("a permutation"))
            .collect(),
        states: Vec::with_capacity(states.len()),
        links: Vec::with_capacity(raw_links.iter().map(Vec::len).sum()),
        link_off: Vec::with_capacity(states.len() + 1),
        routines: Vec::new(),
        req_lists: Vec::new(),
        edges: canon_edges.iter().map(|&e| e.clone()).collect(),
        by_routine: HashMap::new(),
    };
    let mut interner = ArenaInterner::default();
    for &old in &s_order {
        let mut st = states[old].take().expect("a permutation");
        st.producer = p_rank[st.producer];
        let mut links: Vec<ConeLink> = std::mem::take(&mut raw_links[old])
            .into_iter()
            .map(|l| ConeLink {
                callee_state: s_rank[l.callee_state],
                edge: e_rank[l.edge],
            })
            .collect();
        links.sort_unstable_by_key(|l| (l.edge, l.callee_state));
        links.dedup_by_key(|l| (l.edge, l.callee_state));
        let routine = Arc::clone(&st.routine);
        let ix = arena.push_state(st, links, &mut interner);
        arena.by_routine.entry(routine).or_default().push(ix);
    }

    let mut reps: Reps = HashMap::new();
    let mut resolved: ResolvedByRoutine = HashMap::new();
    for (ix, s) in arena.states.iter().enumerate() {
        if s.seed {
            continue;
        }
        let first_hop = canon_edges[arena
            .links_of(ix)
            .iter()
            .find(|l| arena.states[l.callee_state()].dist() + 1 == s.dist())
            .expect("a non-seed state has a shortest link")
            .edge()];
        let rep = reps
            .entry((s.producer(), s.t.clone()))
            .or_insert_with(|| Arc::new(rep_for(&arena.producers[s.producer()].fact, &s.t)));
        resolved
            .entry(Arc::clone(arena.routine_of(ix)))
            .or_default()
            .push(ResolvedEntry {
                state: ix,
                rep: Arc::clone(rep),
                dist: s.dist(),
                first_hop,
            });
    }
    (arena, resolved, reps)
}

/// The transitive product-state solve over the typed graph's INCOMING edges,
/// returned in canonical (rank) order ([`finalize`]): the result does not
/// depend on the order of `producers`, of the graph's edges or of the model's
/// routines. (Production composes through [`solve_seeded_fresh`].)
#[cfg(test)]
pub(crate) fn solve<'g>(
    producers: Vec<Producer>,
    g: &'g TypedEdgeGraph,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, FrameGuards>,
) -> (ConeArena, ResolvedByRoutine<'g>) {
    let (arena, resolved, _) = solve_seeded(producers, g, routines_by_id, frames, None);
    (arena, resolved)
}

/// The previous revision's solve, for [`solve_seeded`] (context-server
/// design §6.10 "Producers", stage 5): its finalized arena, the per-routine
/// input digests it was solved over ([`super::capability_cone::pd_input_digests`])
/// and the current ones.
pub(crate) struct PdReuse<'a> {
    pub old: &'a ConeArena,
    pub old_digests: &'a HashMap<String, [u8; 32]>,
    pub new_digests: &'a HashMap<String, [u8; 32]>,
}

/// What [`solve_seeded`] reused.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PdSolveReport {
    /// Producers of this solve.
    pub producers: usize,
    /// Producers whose states were copied from the previous arena.
    pub reused: usize,
    /// Routines whose solve inputs changed (Δ).
    pub delta_routines: usize,
    /// States copied from the previous arena.
    pub reused_states: usize,
}

/// For each of `producers`, the previous arena's index of the same producer
/// when its states may be copied, else `None` (re-solve). Design §6.10:
/// a producer is affected when its owner is reachable from Δ in the NEW
/// graph (Δ = the routines whose input digest changed, appeared or
/// vanished; a state of the producer can only be created, removed or
/// changed at a routine that reaches the owner), when it held a state at a
/// routine of Δ in the OLD arena (a removed edge or a changed row of a
/// routine the producer reached), or when its fact is new or changed. The
/// states never interact across producers, so every other producer's states,
/// links and distances are exactly the previous solve's.
fn reusable(
    producers: &[Producer],
    g: &TypedEdgeGraph,
    reuse: &PdReuse<'_>,
) -> (Vec<Option<usize>>, usize) {
    let mut delta: HashSet<&str> = HashSet::new();
    for (id, d) in reuse.new_digests {
        if reuse.old_digests.get(id) != Some(d) {
            delta.insert(id);
        }
    }
    for id in reuse.old_digests.keys() {
        if !reuse.new_digests.contains_key(id) {
            delta.insert(id);
        }
    }
    // Forward reachability from Δ in the new graph (callers reach callees).
    let mut reach: HashSet<&str> = delta.clone();
    let mut queue: Vec<&str> = delta.iter().copied().collect();
    while let Some(r) = queue.pop() {
        for e in g.outgoing.get(r).map_or(&[][..], Vec::as_slice) {
            if reach.insert(e.to.as_str()) {
                queue.push(e.to.as_str());
            }
        }
    }
    // Producers with a state at a routine of Δ in the old arena.
    let mut old_hit: HashSet<usize> = HashSet::new();
    for r in &delta {
        for &s in reuse.old.by_routine.get(*r).map_or(&[][..], Vec::as_slice) {
            old_hit.insert(reuse.old.states[s].producer());
        }
    }
    let old_ix: HashMap<(&str, &str), usize> = reuse
        .old
        .producers
        .iter()
        .enumerate()
        .map(|(i, p)| ((&*p.owner, p.operation_id.as_str()), i))
        .collect();
    let out = producers
        .iter()
        .map(|p| {
            if reach.contains(&*p.owner) {
                return None;
            }
            let o = *old_ix.get(&(&*p.owner, p.operation_id.as_str()))?;
            (!old_hit.contains(&o) && reuse.old.producers[o].fact == p.fact).then_some(o)
        })
        .collect();
    (out, delta.len())
}

/// [`solve`], copying from `reuse` the states of every producer
/// [`reusable`] leaves untouched and solving only the others; the finalized
/// arena equals a full solve's (the same states, links and distances, then
/// the same canonical order). (Tests; production reads the fresh set too:
/// [`solve_seeded_fresh`].)
#[cfg(test)]
pub(crate) fn solve_seeded<'g>(
    producers: Vec<Producer>,
    g: &'g TypedEdgeGraph,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, FrameGuards>,
    reuse: Option<&PdReuse<'_>>,
) -> (ConeArena, ResolvedByRoutine<'g>, PdSolveReport) {
    let (arena, resolved, report, _) =
        solve_seeded_fresh(producers, g, routines_by_id, frames, reuse);
    (arena, resolved, report)
}

/// The identity `(owner, operation id)` of a producer.
pub(crate) type ProducerId = (Arc<str>, String);

/// Design §6.10 Δ_pd_output, for a fold's per-routine rows: the routines
/// whose own resolved entries may differ between the previous arena `old`
/// and `new`. An entry is what the derived fold and the raw emission read
/// of a non-seed state — its producer's fact with the state's temp state,
/// its distance and its first hop — so a routine's projection is the list,
/// in state order, of `(producer, fact, t, reqs, seed, dist, first-hop edge)`
/// over its states. Only the states of `fresh` producers (solved afresh in
/// `new`) and of `old` producers that `new` does not have can differ: every
/// other producer's states were copied whole. So a routine is in Δ when it
/// holds such a state in either arena and its projection over those
/// producers differs. The state order is producer-major by identity (stage
/// 1b), so equal projections over the affected producers, with the copied
/// producers' entries equal by construction, give equal entry lists.
pub(crate) fn pd_output_delta(
    old: &ConeArena,
    new: &ConeArena,
    fresh: &HashSet<ProducerId>,
) -> HashSet<Arc<str>> {
    let id_of =
        |p: &Producer| -> (Arc<str>, String) { (Arc::clone(&p.owner), p.operation_id.clone()) };
    let new_ids: HashSet<ProducerId> = new.producers.iter().map(id_of).collect();
    let affected_old: Vec<bool> = old
        .producers
        .iter()
        .map(|p| {
            let id = id_of(p);
            fresh.contains(&id) || !new_ids.contains(&id)
        })
        .collect();
    let affected_new: Vec<bool> = new
        .producers
        .iter()
        .map(|p| fresh.contains(&id_of(p)))
        .collect();
    type Proj<'a> = (
        &'a str,
        &'a str,
        &'a CapabilityFact,
        &'a TempState,
        &'a [Req],
        bool,
        usize,
        Option<&'a str>,
    );
    fn project<'a>(a: &'a ConeArena, affected: &[bool]) -> HashMap<&'a str, Vec<Proj<'a>>> {
        let mut out: HashMap<&'a str, Vec<Proj<'a>>> = HashMap::new();
        for (ix, s) in a.states.iter().enumerate() {
            if !affected[s.producer()] {
                continue;
            }
            let p = &a.producers[s.producer()];
            let first_hop = (!s.seed)
                .then(|| {
                    a.links_of(ix)
                        .iter()
                        .find(|l| a.states[l.callee_state()].dist() + 1 == s.dist())
                        .map(|l| a.edges[l.edge()].sort_key.as_str())
                })
                .flatten();
            out.entry(&**a.routine_of(ix)).or_default().push((
                &p.owner,
                &p.operation_id,
                &p.fact,
                &s.t,
                a.reqs_of(ix),
                s.seed,
                s.dist(),
                first_hop,
            ));
        }
        out
    }
    let (po, pn) = (project(old, &affected_old), project(new, &affected_new));
    po.keys()
        .chain(pn.keys())
        .filter(|r| po.get(*r) != pn.get(*r))
        .map(|r| Arc::from(*r))
        .collect()
}

/// One incoming typed edge of a routine, with everything the walk reads of
/// its caller looked up once, not once per crossing: the caller's interned
/// name, row and guard frame, and the caller's own guard on the site it
/// takes the edge at (a call site, or the record op that fires an
/// `implicit-trigger` edge, CR3).
struct InEdge<'g, 'a> {
    from: &'g str,
    e: &'g TypedOutEdge,
    name: &'a Arc<str>,
    caller: Option<&'a ModelRoutine>,
    frame: Option<&'a FrameGuards>,
    edge_reqs: &'a [Req],
}

/// Callee → its incoming edges, in `(sort_key, from)` order. Fx (ENG-98): its
/// order never reaches output (each list is sorted on its own).
type Incoming<'g, 'a> = crate::fxhash::FxHashMap<&'g str, Vec<InEdge<'g, 'a>>>;

/// One fresh producer's solve in its own indices (plan 2026-11-03 L2): its
/// states in BFS order, the seed first; their incoming links, laid out as
/// [`WorkArena`]'s, every index local; and the graph edges those cross, each
/// once by address, with its `from`.
struct FreshSolve<'g, 'a> {
    states: Vec<WorkState<'a>>,
    links: Vec<ArenaLink>,
    edges: Vec<(&'g str, &'g TypedOutEdge)>,
}

/// How [`solve_core`] walks the fresh producers.
#[derive(Clone, Copy)]
enum Walk {
    /// Each fresh producer on a rayon worker ([`solve_producer`]), the
    /// results concatenated in producer order.
    Parallel,
    /// The walk before plan 2026-11-03 L2, the oracle of the parallel one:
    /// one BFS queue over every fresh producer's states, interleaved, with
    /// one state and edge numbering ([`solve_fresh_serial`]), finalized by
    /// the serial [`finalize_serial`].
    #[cfg(test)]
    Serial,
}

/// A fresh producer's seed `(owner, PD(i0), site reqs of p)` (module doc),
/// the owner by its interned name.
fn seed_of<'a>(
    prod: &Producer,
    names: &'a HashSet<Arc<str>>,
    frames: &HashMap<String, FrameGuards>,
) -> (&'a Arc<str>, TempState, Vec<Req>) {
    let i0 = producer_param(&prod.fact).expect("a producer is parameter-dependent");
    let reqs = frames
        .get(&*prod.owner)
        .and_then(|fg| site_reqs(fg, &prod.fact))
        .cloned()
        .unwrap_or_default();
    let owner = names
        .get(&*prod.owner)
        .expect("every producer's owner is interned");
    (owner, TempState::ParameterDependent(i0), reqs)
}

/// A state of one producer's walk, `(routine, t, reqs)` with the routine by its interned
/// address (the producer is the walk's).
type SolveKey = (*const u8, TempState, Vec<Req>);

/// The fewest producers in a chunk (ENG-121). A solve with fewer fresh producers than this
/// per thread (a resident refresh after an edit) walks them one per chunk, as before, so the
/// workers balance uneven walks.
const MIN_SOLVE_CHUNK: usize = 4;

/// One chunk's scratch for [`solve_producer`] (ENG-121): its visited set, its edge index and
/// its links as found, cleared per producer and reused across the chunk, so a producer's walk
/// does not grow them again from empty. Their rehashing was 4.2-4.9 % of the sampled CPU
/// of a one-shot prove or analyze, and fell by 1.3-1.8 points (CHANGELOG ENG-121).
#[derive(Default)]
struct SolveScratch {
    ix_of: crate::fxhash::FxHashMap<SolveKey, StateIx>,
    edge_ix: crate::fxhash::FxHashMap<*const TypedOutEdge, usize>,
    /// `(the state a link leads to, the link)`.
    found: Vec<(StateIx, ArenaLink)>,
}

/// One fresh producer's BFS (plan 2026-11-03 L2), on any thread. It reads
/// only shared, immutable inputs (the interned names, the incoming edges,
/// the rows and frames; [`cross_edge`] is a pure function of them) and
/// writes only its own [`FreshSolve`]. A state's key includes its producer
/// and every link joins two states of one producer, so nothing one producer
/// finds depends on another: the serial walk ([`Walk::Serial`]) interleaves
/// the producers in one FIFO queue, and that queue restricted to one
/// producer is this one, so each state, link and distance is the same.
/// `scratch` (ENG-121) is cleared first, so the answer does not depend on it.
fn solve_producer<'g, 'a>(
    p: usize,
    prod: &Producer,
    names: &'a HashSet<Arc<str>>,
    incoming: &Incoming<'g, 'a>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, FrameGuards>,
    scratch: &mut SolveScratch,
) -> FreshSolve<'g, 'a> {
    let mut states: Vec<WorkState<'a>> = Vec::new();
    let mut edges: Vec<(&'g str, &'g TypedOutEdge)> = Vec::new();
    type Key = SolveKey;
    /// Appends the state `key` names at `name` (`key.0` is its address).
    fn push<'a>(
        states: &mut Vec<WorkState<'a>>,
        ix_of: &mut crate::fxhash::FxHashMap<Key, StateIx>,
        p: usize,
        name: &'a Arc<str>,
        key: Key,
        seed: bool,
        dist: usize,
    ) -> StateIx {
        let ix = states.len();
        states.push(WorkState {
            producer: index_u32(p, "producer index"),
            routine: name,
            t: key.1.clone(),
            reqs: key.2.as_slice().into(),
            seed,
            dist: index_u32(dist, "distance"),
            links_end: 0,
        });
        ix_of.insert(key, ix);
        ix
    }
    let addr = |name: &Arc<str>| Arc::as_ptr(name).cast::<u8>();
    // Fx (ENG-98): both maps are only looked up, never iterated. All empty at the start of every
    // producer (no state of one walk reaches another's); their capacity is kept.
    let SolveScratch {
        ix_of,
        edge_ix,
        found,
    } = scratch;
    ix_of.clear();
    edge_ix.clear();
    found.clear();
    let (owner, t0, reqs0) = seed_of(prod, names, frames);
    let key = (addr(owner), t0, reqs0);
    push(&mut states, ix_of, p, owner, key, true, 0);
    // States are appended in BFS order, so `states` is its own queue (so
    // `dist` is the shortest distance).
    let mut s: StateIx = 0;
    while s < states.len() {
        let st = &states[s];
        let c = st.routine;
        let (t, reqs, dist) = (st.t.clone(), st.reqs.clone(), st.dist as usize);
        let callee = routines_by_id.get(&**c).copied();
        for ie in incoming.get(&**c).map_or(&[][..], Vec::as_slice) {
            let Some((t2, reqs2)) = cross_producer(&prod.fact, &t, &reqs, ie, callee) else {
                continue;
            };
            let key = (addr(ie.name), t2, reqs2);
            let ix = match ix_of.get(&key) {
                Some(&ix) => ix,
                None => push(&mut states, ix_of, p, ie.name, key, false, dist + 1),
            };
            let edge = *edge_ix.entry(std::ptr::from_ref(ie.e)).or_insert_with(|| {
                edges.push((ie.from, ie.e));
                edges.len() - 1
            });
            let link = ArenaLink {
                callee_state: index_u32(s, "state index"),
                edge: index_u32(edge, "edge index"),
            };
            found.push((ix, link));
        }
        s += 1;
    }
    // The links, state after state (a counting sort): `links_end` counts a state's links, then
    // says where they start, then moves to their end as they are placed. No sum passes the
    // checked total.
    index_u32(found.len(), "link count");
    for &(ix, _) in &*found {
        states[ix].links_end += 1;
    }
    let mut start = 0;
    for st in &mut states {
        start += std::mem::replace(&mut st.links_end, start);
    }
    let unplaced = ArenaLink {
        callee_state: 0,
        edge: 0,
    };
    let mut links = vec![unplaced; found.len()];
    for (ix, link) in found.drain(..) {
        let at = &mut states[ix].links_end;
        links[*at as usize] = link;
        *at += 1;
    }
    FreshSolve {
        states,
        links,
        edges,
    }
}

/// [`Walk::Serial`]: the walk as it was before plan 2026-11-03 L2, kept as
/// the oracle the parallel walk is checked against ([`test_serial`]). Every
/// fresh producer's seed is appended to `states`, then ONE BFS queue
/// (`states` itself, from the first seed) expands all their states,
/// interleaved, with one visited set keyed by `(producer, routine, t, reqs)`
/// and one edge table.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn solve_fresh_serial<'g>(
    fresh_ps: &[usize],
    producers: &[Producer],
    names: &HashSet<Arc<str>>,
    incoming: &Incoming<'g, '_>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, FrameGuards>,
    states: &mut Vec<ConeState>,
    raw_links: &mut Vec<Vec<ConeLink>>,
    edges: &mut Vec<(&'g str, &'g TypedOutEdge)>,
    edge_ix: &mut HashMap<*const TypedOutEdge, usize>,
) {
    type Key = (usize, Arc<str>, TempState, Vec<Req>);
    fn push(
        states: &mut Vec<ConeState>,
        ix_of: &mut HashMap<Key, StateIx>,
        raw_links: &mut Vec<Vec<ConeLink>>,
        key: Key,
        seed: bool,
        dist: usize,
    ) -> StateIx {
        let ix = states.len();
        let (producer, routine, t, reqs) = key.clone();
        states.push(ConeState {
            producer,
            routine,
            t,
            reqs,
            seed,
            dist,
            links: 0..0,
        });
        raw_links.push(Vec::new());
        ix_of.insert(key, ix);
        ix
    }
    let mut ix_of: HashMap<Key, StateIx> = HashMap::new();
    let first = states.len();
    for &p in fresh_ps {
        let (owner, t0, reqs0) = seed_of(&producers[p], names, frames);
        let key = (p, Arc::clone(owner), t0, reqs0);
        push(states, &mut ix_of, raw_links, key, true, 0);
    }
    let mut s: StateIx = first;
    while s < states.len() {
        let st = &states[s];
        let (p, c, t, reqs, dist) = (
            st.producer,
            Arc::clone(&st.routine),
            st.t.clone(),
            st.reqs.clone(),
            st.dist,
        );
        let callee = routines_by_id.get(&*c).copied();
        for ie in incoming.get(&*c).map_or(&[][..], Vec::as_slice) {
            let Some((t2, reqs2)) = cross_producer(&producers[p].fact, &t, &reqs, ie, callee)
            else {
                continue;
            };
            let key = (p, Arc::clone(ie.name), t2, reqs2);
            let ix = match ix_of.get(&key) {
                Some(&ix) => ix,
                None => push(states, &mut ix_of, raw_links, key, false, dist + 1),
            };
            let edge = *edge_ix.entry(std::ptr::from_ref(ie.e)).or_insert_with(|| {
                edges.push((ie.from, ie.e));
                edges.len() - 1
            });
            raw_links[ix].push(ConeLink {
                callee_state: s,
                edge,
            });
        }
        s += 1;
    }
}

/// What [`solve_core`] returns: the finalized arena and entries, the report,
/// the fresh producers' identities, and the interner and reps the census
/// charges.
type Solved<'g> = (
    ConeArena,
    ResolvedByRoutine<'g>,
    PdSolveReport,
    HashSet<ProducerId>,
    HashSet<Arc<str>>,
    Reps,
);

/// [`solve_seeded`], also returning the identities of the producers it
/// solved afresh (every producer when `reuse` is `None`): the cone store's
/// Δ_pd_output reads the states of exactly these, and of the previous
/// arena's producers that are gone (design §6.10).
///
/// The fresh producers are solved in parallel, one per rayon worker
/// (plan 2026-11-03 L2, [`solve_producer`]); the finalized arena equals the
/// serial walk's (`==`). Under `cfg(test)`, while a [`test_serial`] guard is
/// alive, every solve also runs the serial walk and asserts exactly that.
pub(crate) fn solve_seeded_fresh<'g>(
    producers: Vec<Producer>,
    g: &'g TypedEdgeGraph,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, FrameGuards>,
    reuse: Option<&PdReuse<'_>>,
) -> (
    ConeArena,
    ResolvedByRoutine<'g>,
    PdSolveReport,
    HashSet<ProducerId>,
) {
    crate::engine::perf_trace::counter_delta("build.pd_solve", 1);
    // A workspace without producers pays nothing.
    if producers.is_empty() {
        return (
            ConeArena::default(),
            HashMap::new(),
            PdSolveReport::default(),
            HashSet::new(),
        );
    }
    #[cfg(test)]
    let oracle = test_serial::checking().then(|| producers.clone());
    let (arena, resolved, report, fresh, names, reps) =
        solve_core(producers, g, routines_by_id, frames, reuse, Walk::Parallel);
    #[cfg(test)]
    if let Some(producers) = oracle {
        let (a, r, rep, f, _, _) =
            solve_core(producers, g, routines_by_id, frames, reuse, Walk::Serial);
        assert!(
            a == arena,
            "the parallel solve's arena differs from the serial walk's"
        );
        assert!(
            r == resolved,
            "the parallel solve's entries differ from the serial walk's"
        );
        assert_eq!(rep, report, "the reports differ");
        assert_eq!(f, fresh, "the fresh producers differ");
        test_serial::CHECKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    census(&arena, &resolved, &names, &reps);
    (arena, resolved, report, fresh)
}

/// The solve behind [`solve_seeded_fresh`], over a non-empty producer list:
/// Δ and the copy of the reused producers (stage 5), the fresh producers
/// walked as `walk` says, then [`finalize`].
fn solve_core<'g>(
    producers: Vec<Producer>,
    g: &'g TypedEdgeGraph,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, FrameGuards>,
    reuse: Option<&PdReuse<'_>>,
    walk: Walk,
) -> Solved<'g> {
    let mut report = PdSolveReport {
        producers: producers.len(),
        ..Default::default()
    };
    // The solve's working states until `finalize` stores them compactly (ENG-104).
    let mut arena = WorkArena {
        producers,
        states: Vec::new(),
        links: Vec::new(),
    };
    let delta_span = crate::engine::perf_trace::span("cone", "pd.delta");
    let mut copy_from: Vec<Option<usize>> = vec![None; arena.producers.len()];
    if let Some(reuse) = reuse {
        let (c, d) = reusable(&arena.producers, g, reuse);
        copy_from = c;
        report.delta_routines = d;
    }
    drop(delta_span);

    // Every routine name a state can carry, interned up front and read-only
    // from here on, so the workers below share it (plan 2026-11-03 L2): a
    // state sits at its producer's owner (a seed) or at the `from` of the
    // graph edge it was reached across. The names no state took are dropped
    // after `finalize`, so the interner then holds exactly the states' routines.
    let mut names: HashSet<Arc<str>> =
        HashSet::with_capacity(g.outgoing.len() + arena.producers.len());
    for from in g.outgoing.keys() {
        names.insert(Arc::from(from.as_str()));
    }
    for p in &arena.producers {
        if !names.contains(&*p.owner) {
            names.insert(Arc::from(&*p.owner));
        }
    }
    // `ConeArena::edges` while solving: each distinct graph edge, by address,
    // with its `from` (the edge rank reads it, [`finalize`]).
    let mut edges: Vec<(&'g str, &'g TypedOutEdge)> = Vec::new();
    let mut edge_ix: HashMap<*const TypedOutEdge, usize> = HashMap::new();
    let mut incoming: Incoming<'g, '_> = Incoming::default();
    for (from, list) in &g.outgoing {
        let name = names.get(from.as_str()).expect("every `from` is interned");
        let caller = routines_by_id.get(from.as_str()).copied();
        let frame = frames.get(from.as_str());
        for e in list {
            let edge_reqs = match (frame, e.site()) {
                (Some(fg), Some(site)) => fg.by_site.get(site).map_or(&[][..], Vec::as_slice),
                _ => &[],
            };
            incoming.entry(e.to.as_str()).or_default().push(InEdge {
                from: from.as_str(),
                e,
                name,
                caller,
                frame,
                edge_reqs,
            });
        }
    }
    for list in incoming.values_mut() {
        list.sort_by(|a, b| a.e.sort_key.cmp(&b.e.sort_key).then(a.from.cmp(b.from)));
    }

    // Stage 5: the reused producers' states, links and edges, copied from the
    // previous arena (each producer's states are one contiguous range there:
    // the canonical order is producer-major). An edge is re-found in the
    // current graph by its full identity; its absence would mean the
    // producer's inputs moved without Δ seeing it, so that producer is solved
    // afresh instead (and counted as not reused).
    if let Some(reuse) = reuse.filter(|_| copy_from.iter().any(Option::is_some)) {
        let copy_span = crate::engine::perf_trace::span("cone", "pd.copy");
        let old = reuse.old;
        let mut start = vec![usize::MAX; old.producers.len()];
        let mut end = vec![0usize; old.producers.len()];
        for (ix, s) in old.states.iter().enumerate() {
            start[s.producer()] = start[s.producer()].min(ix);
            end[s.producer()] = ix + 1;
        }
        type FromEdge<'g> = (&'g str, &'g TypedOutEdge);
        let mut by_from: HashMap<(&str, &str), Vec<FromEdge<'g>>> = HashMap::new();
        for (from, list) in &g.outgoing {
            for e in list {
                by_from
                    .entry((from.as_str(), e.sort_key.as_str()))
                    .or_default()
                    .push((from.as_str(), e));
            }
        }
        // Each old edge is re-found once (an arena edge has one `from`: its
        // identity includes it), then each link maps by index.
        const UNSEEN: usize = usize::MAX;
        const MISSING: usize = usize::MAX - 1;
        let mut new_edge: Vec<usize> = vec![UNSEEN; old.edges.len()];
        let mut map_edge = |from: &str, oe: usize| -> usize {
            if new_edge[oe] == UNSEEN {
                let e = &old.edges[oe];
                new_edge[oe] = by_from
                    .get(&(from, e.sort_key.as_str()))
                    .and_then(|v| {
                        v.iter()
                            .copied()
                            .find(|(f, c)| edge_cmp((f, c), (from, e)) == std::cmp::Ordering::Equal)
                    })
                    .map_or(MISSING, |(f, c)| {
                        *edge_ix.entry(std::ptr::from_ref(c)).or_insert_with(|| {
                            edges.push((f, c));
                            edges.len() - 1
                        })
                    });
            }
            new_edge[oe]
        };
        // The previous revision's routine names, by address, to this solve's.
        let mut names_of: HashMap<*const u8, &Arc<str>> = HashMap::new();
        for (p, slot) in copy_from.iter_mut().enumerate() {
            let Some(o) = *slot else { continue };
            let (s0, s1) = (start[o], end[o]);
            debug_assert!(
                s0 < s1 && old.states[s0..s1].iter().all(|s| s.producer() == o),
                "a producer's states are one range"
            );
            // First every link's edge in the current graph, then the copy.
            let complete = (s0..s1).all(|ix| {
                old.links_of(ix)
                    .iter()
                    .all(|l| map_edge(old.routine_of(ix), l.edge()) != MISSING)
            });
            if !complete {
                debug_assert!(false, "a reused producer's edge is missing from the graph");
                *slot = None;
                continue;
            }
            let base = arena.states.len();
            for ix in s0..s1 {
                let st = &old.states[ix];
                let old_routine = old.routine_of(ix);
                arena
                    .links
                    .extend(old.links_of(ix).iter().map(|l| ArenaLink {
                        callee_state: index_u32(base + (l.callee_state() - s0), "state index"),
                        edge: index_u32(map_edge(old_routine, l.edge()), "edge index"),
                    }));
                // Interned: a seed sits at its producer's owner, and any other
                // state has a link whose edge was just re-found in the graph
                // with `from` = this routine.
                let routine = names_of.entry(old_routine.as_ptr()).or_insert_with(|| {
                    names
                        .get(&**old_routine)
                        .expect("a copied state's routine is interned")
                });
                arena.states.push(WorkState {
                    producer: index_u32(p, "producer index"),
                    routine,
                    t: st.t.clone(),
                    reqs: old.reqs_of(ix).into(),
                    seed: st.seed,
                    dist: st.dist,
                    links_end: index_u32(arena.links.len(), "link count"),
                });
            }
            report.reused += 1;
            report.reused_states += s1 - s0;
        }
        drop(copy_span);
    }
    let fresh: HashSet<ProducerId> = copy_from
        .iter()
        .zip(&arena.producers)
        .filter(|(from, _)| from.is_none())
        .map(|(_, p)| (Arc::clone(&p.owner), p.operation_id.clone()))
        .collect();

    // Only the fresh producers are walked: a copied state's links are copied.
    let fresh_ps: Vec<usize> = (0..copy_from.len())
        .filter(|&p| copy_from[p].is_none())
        .collect();
    let walk_span = crate::engine::perf_trace::span("cone", "pd.walk");
    match walk {
        Walk::Parallel => {
            use rayon::prelude::*;
            // ENG-121: the producers in chunks (about eight per thread, at least
            // `MIN_SOLVE_CHUNK`; a small solve, one producer per chunk), each walked by one
            // `SolveScratch`, so a scratch grows
            // to its chunk's largest walk once instead of from empty per producer. (Rayon's
            // `map_init` makes one per split, and work stealing splits it small: on CDO
            // it removed little.) The walks' answers do not depend on it (it is cleared
            // per producer); the chunks keep producer order.
            let threads = rayon::current_num_threads().max(1);
            let per = if fresh_ps.len() < MIN_SOLVE_CHUNK * threads {
                // A small solve: one producer per chunk, as before ENG-121, so the
                // workers balance uneven walks.
                1
            } else {
                fresh_ps.len().div_ceil(threads * 8).max(MIN_SOLVE_CHUNK)
            };
            let solved: Vec<FreshSolve<'g, '_>> = fresh_ps
                .par_chunks(per)
                .flat_map_iter(|chunk| {
                    let mut scratch = SolveScratch::default();
                    chunk
                        .iter()
                        .map(|&p| {
                            solve_producer(
                                p,
                                &arena.producers[p],
                                &names,
                                &incoming,
                                routines_by_id,
                                frames,
                                &mut scratch,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            drop(walk_span);
            // Concatenate in producer order: each producer's states and links
            // move to the end, its local state indices shifted by where its
            // states start and its local edges mapped to the solve's edge
            // table, deduplicated by address (two producers crossing one
            // edge share its entry).
            let _concat = crate::engine::perf_trace::span("cone", "pd.concat");
            let total: usize = solved.iter().map(|f| f.states.len()).sum();
            let total_links: usize = solved.iter().map(|f| f.links.len()).sum();
            // No sum below passes these two checked totals.
            index_u32(arena.states.len() + total, "state count");
            index_u32(arena.links.len() + total_links, "link count");
            arena.states.reserve_exact(total);
            arena.links.reserve_exact(total_links);
            for f in solved {
                let base = index_u32(arena.states.len(), "state count");
                let links_base = index_u32(arena.links.len(), "link count");
                let to_solve: Vec<u32> = f
                    .edges
                    .iter()
                    .map(|&(from, e)| {
                        let edge = *edge_ix.entry(std::ptr::from_ref(e)).or_insert_with(|| {
                            edges.push((from, e));
                            edges.len() - 1
                        });
                        index_u32(edge, "edge index")
                    })
                    .collect();
                arena.states.extend(f.states.into_iter().map(|mut s| {
                    s.links_end += links_base;
                    s
                }));
                arena.links.extend(f.links.iter().map(|l| ArenaLink {
                    callee_state: l.callee_state + base,
                    edge: to_solve[l.edge()],
                }));
            }
        }
        #[cfg(test)]
        Walk::Serial => {
            let (mut states, mut raw_links) = arena.loose();
            solve_fresh_serial(
                &fresh_ps,
                &arena.producers,
                &names,
                &incoming,
                routines_by_id,
                frames,
                &mut states,
                &mut raw_links,
                &mut edges,
                &mut edge_ix,
            );
            drop(walk_span);
            let (arena, resolved, reps) =
                finalize_serial(arena.producers, states, raw_links, edges, &names);
            return (arena, resolved, report, fresh, names.clone(), reps);
        }
    }
    drop(incoming);
    drop(edge_ix);

    let finalize_span = crate::engine::perf_trace::span("cone", "pd.finalize");
    let (mut arena, mut resolved, reps) = finalize(arena, edges, &names);
    // Exactly the states' routines.
    names.retain(|n| arena.by_routine.contains_key(n));
    drop(finalize_span);
    // Growth slack is up to half of each pushed `Vec`; the solve is read-only
    // from here on.
    arena.states.shrink_to_fit();
    arena.links.shrink_to_fit();
    arena.by_routine.values_mut().for_each(Vec::shrink_to_fit);
    resolved.values_mut().for_each(Vec::shrink_to_fit);
    (arena, resolved, report, fresh, names, reps)
}

/// Test hook (plan 2026-11-03 L2): while a guard from [`check_against_serial`]
/// is alive, every [`solve_seeded_fresh`] also runs the serial walk
/// ([`Walk::Serial`]) over the same inputs and asserts the two results are
/// equal (`==`: arena, entries, report, fresh producers). Process-global, as
/// [`test_shuffle`] is: the cone can run on rayon workers, and another test
/// that solves while a guard is alive is only checked too.
#[cfg(test)]
pub(crate) mod test_serial {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// Guards alive.
    static ON: AtomicUsize = AtomicUsize::new(0);
    /// Solves checked against the serial walk, process-wide.
    pub(crate) static CHECKED: AtomicUsize = AtomicUsize::new(0);

    pub(crate) struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            ON.fetch_sub(1, SeqCst);
        }
    }

    pub(crate) fn check_against_serial() -> Guard {
        ON.fetch_add(1, SeqCst);
        Guard
    }

    pub(crate) fn checking() -> bool {
        ON.load(SeqCst) > 0
    }
}

/// D1.4: charge one solve to the `ALSEM_CONES_CENSUS` counters.
fn census(
    arena: &ConeArena,
    resolved: &ResolvedByRoutine,
    names: &HashSet<Arc<str>>,
    reps: &HashMap<(usize, TempState), Arc<CapabilityFact>>,
) {
    use crate::engine::l5::detector_context::cones_census as cc;
    if crate::engine::census::enabled() {
        // #160 §4.1.5: the two halves of §4.1.1, one bucket line each per solve.
        // Bytes and allocations come from ONE walk each, so they describe the
        // same allocations (final panel F2-2).
        use crate::engine::census::{Kind, bucket};
        crate::census_hook::mark("census.arena");
        let a = arena_tally(arena);
        bucket("arena.link_graph", a.bytes, a.allocs, Kind::Exact);
        let w = working_tally(resolved, names, reps);
        bucket("arena.working", w.bytes, w.allocs, Kind::Exact);
    }
    if !cc::enabled() {
        return;
    }
    cc::add(&cc::PD_PRODUCERS, arena.producers.len() as u64);
    cc::add(&cc::PD_STATES, arena.states.len() as u64);
    cc::add(&cc::PD_LINKS, arena.links.len() as u64);
    cc::add(
        &cc::PD_ENTRIES,
        resolved.values().map(Vec::len).sum::<usize>() as u64,
    );
    cc::add(&cc::PD_EDGES, arena.edges.len() as u64);
    cc::add_gated(&cc::PD_SOLVE_BYTES_ARENA, arena_tally(arena).bytes as u64);
    cc::add_gated(
        &cc::PD_SOLVE_BYTES_WORKING,
        working_tally(resolved, names, reps).bytes as u64,
    );
}

/// One heap block of `bytes` (nothing when empty).
fn block(t: &mut Tally, bytes: usize) {
    if bytes > 0 {
        t.bytes += bytes;
        t.allocs += 1;
    }
}

/// `v`'s buffer at capacity.
fn vec_block<T>(t: &mut Tally, v: &Vec<T>) {
    block(t, v.capacity() * std::mem::size_of::<T>());
}

/// `m`'s table at capacity: `capacity × (key + value + 1 control byte)`.
fn map_block<K, V>(t: &mut Tally, m: &HashMap<K, V>) {
    block(
        t,
        m.capacity() * (std::mem::size_of::<K>() + std::mem::size_of::<V>() + 1),
    );
}

/// An `Arc` allocation's strong + weak counts.
const ARC_HEADER: usize = 2 * std::mem::size_of::<usize>();

/// One `Arc<CapabilityFact>` allocation plus every allocation the fact owns.
fn arc_fact(t: &mut Tally, f: &CapabilityFact) {
    block(t, ARC_HEADER + std::mem::size_of::<CapabilityFact>());
    let h = super::cone_census::capability_fact_heap(f);
    t.bytes += h.bytes;
    t.allocs += h.allocs;
}

/// The arena half of one solve (spec §4.1.1 G-1): producers, states, links,
/// edges and `by_routine`, the part step 6 may retain. Bytes and allocations.
///
/// Counting rules (shared with [`working_tally`]): every `Vec` and hash table
/// at its CAPACITY (hash tables as `capacity × (key + value + 1 control
/// byte)`), every owned string at its capacity, plus `reqs` and fact heap (a
/// fact's strings by length, `cone_census`'s rule). A shared allocation counts
/// ONCE: each interned routine name, each rep, each edge in `ConeArena::edges`.
/// A `ResolvedEntry`'s `first_hop` borrows the graph, which the solve does not
/// own. Allocator per-allocation overhead is not modeled.
pub(crate) fn arena_tally(arena: &ConeArena) -> Tally {
    let mut t = Tally::default();
    vec_block(&mut t, &arena.producers);
    for p in &arena.producers {
        block(&mut t, ARC_HEADER + p.owner.len());
        block(&mut t, p.operation_id.capacity());
        arc_fact(&mut t, &p.fact);
    }
    vec_block(&mut t, &arena.states);
    // ENG-104: the shared requirement lists (one allocation each, index 0 the empty list),
    // the routine table (the names themselves are counted in `working_tally`) and the link
    // offsets.
    vec_block(&mut t, &arena.req_lists);
    for r in &arena.req_lists {
        block(&mut t, std::mem::size_of_val::<[Req]>(r));
    }
    vec_block(&mut t, &arena.routines);
    vec_block(&mut t, &arena.link_off);
    vec_block(&mut t, &arena.links);
    vec_block(&mut t, &arena.edges);
    for e in &arena.edges {
        for s in [Some(&e.to), Some(&e.kind), e.callsite.as_ref()]
            .into_iter()
            .chain([
                e.event_id.as_ref(),
                e.operation_id.as_ref(),
                Some(&e.sort_key),
            ])
            .flatten()
        {
            block(&mut t, s.capacity());
        }
    }
    map_block(&mut t, &arena.by_routine);
    for v in arena.by_routine.values() {
        vec_block(&mut t, v);
    }
    t
}

/// The working-set half of one solve (spec §4.1.1 G-1): the resolved own
/// entries, the interned routine names and the reps, the part step 6 retains
/// or re-solves. Same counting rules as [`arena_tally`].
pub(crate) fn working_tally(
    resolved: &ResolvedByRoutine,
    names: &HashSet<Arc<str>>,
    reps: &HashMap<(usize, TempState), Arc<CapabilityFact>>,
) -> Tally {
    let mut t = Tally::default();
    for n in names {
        block(&mut t, ARC_HEADER + n.len());
    }
    block(
        &mut t,
        names.capacity() * (std::mem::size_of::<Arc<str>>() + 1),
    );
    map_block(&mut t, resolved);
    for v in resolved.values() {
        vec_block(&mut t, v);
    }
    map_block(&mut t, reps);
    for r in reps.values() {
        arc_fact(&mut t, r);
    }
    t
}

/// Test hook (stage 1b, T-arena-canon on corpus apps): `compose_inherited_cones`
/// permutes its producers by [`test_shuffle::SEED`] before the solve. The
/// producers are the solve's only input whose order reaches it: the graph's
/// nodes are sorted and the incoming edges re-sorted before the walk, so the
/// model's routine and call order arrive canonical, and the edge numbering
/// follows the producer order. Process-global, because the cone can run on
/// rayon workers; a canonical solve makes it invisible to any other test.
#[cfg(test)]
pub(crate) mod test_shuffle {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// 0: no permutation.
    pub(crate) static SEED: AtomicU64 = AtomicU64::new(0);
    /// Serializes the tests that set [`SEED`].
    pub(crate) static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A deterministic permutation of `v` (Fisher–Yates over xorshift64).
    pub(crate) fn shuffled<T>(mut v: Vec<T>, seed: u64) -> Vec<T> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        for i in (1..v.len()).rev() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.swap(i, (x % (i as u64 + 1)) as usize);
        }
        v
    }

    pub(crate) fn apply<T>(v: Vec<T>) -> Vec<T> {
        match SEED.load(Ordering::SeqCst) {
            0 => v,
            seed => shuffled(v, seed),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};
    use std::sync::Arc;

    use super::*;
    use crate::engine::l4::capability_cone::{
        CapabilityExtra, CapabilityFact, TypedEdgeGraph, TypedOutEdge,
    };
    use crate::engine::l4::db_effect_solver::tests::{
        pd_arg_binding, pd_call_site, pd_record_op, pd_routine, pd_ts_known, pd_ts_pd,
    };
    use crate::engine::l4::param_guard::FrameGuards;
    use crate::engine::l4::summary::TempState;
    use crate::program::body::features::RECEIVER_PARAM_INDEX;
    use crate::program::model::workspace::{ModelParameter, ModelRoutine};

    fn edge(kind: &str, callsite: Option<&str>, to: &str) -> TypedOutEdge {
        TypedOutEdge::new(
            to.to_string(),
            kind.to_string(),
            callsite.map(str::to_string),
            None,
            None,
        )
    }

    fn param(index: u32, name: &str) -> ModelParameter {
        ModelParameter {
            index,
            name: name.to_string(),
            type_text: "Record Item".to_string(),
            is_var: true,
            is_record: true,
            table_name: Some("Item".to_string()),
            declared_temporary: false,
            copied: Default::default(),
        }
    }

    /// `caller` with one call site `cs` passing `arg` (its source temp state)
    /// for callee param 0.
    fn caller_passing(
        id: &str,
        cs: &str,
        arg: crate::program::body::features::PTempState,
    ) -> ModelRoutine {
        let mut r = pd_routine(id);
        r.call_sites.push(pd_call_site(
            cs,
            "Callee",
            vec![pd_arg_binding(0, Some(arg))],
        ));
        r
    }

    /// ENG-104 limits: an index converts at its type's maximum and fails LOUDLY one past it
    /// (naming the limit and that the field must be widened), never wrapping.
    #[test]
    fn arena_indices_convert_at_their_limit_and_panic_past_it() {
        assert_eq!(index_u32(u32::MAX as usize, "state index"), u32::MAX);
        assert_eq!(reqs_index_u16(u16::MAX as usize), u16::MAX);
        let msg = |r: std::thread::Result<()>| {
            let e = r.expect_err("past the limit must panic");
            e.downcast_ref::<String>().cloned().unwrap_or_default()
        };
        let m = msg(std::panic::catch_unwind(|| {
            index_u32(u32::MAX as usize + 1, "state index");
        }));
        assert!(m.contains("state index") && m.contains("widen"), "{m}");
        let m = msg(std::panic::catch_unwind(|| {
            reqs_index_u16(u16::MAX as usize + 1);
        }));
        assert!(m.contains("u16 limit") && m.contains("widen"), "{m}");
    }

    /// ENG-104, the USE: `push_state` stores the requirement-list index through the checked
    /// conversion. 65,535 distinct lists (indices 1..=65,535, 0 is the empty list) store; the
    /// 65,536th panics instead of wrapping to an existing list's index. DISCRIMINATION: an `as
    /// u16` in `push_state` wraps and stores silently.
    #[test]
    fn push_state_refuses_more_requirement_lists_than_the_index_holds() {
        let mut arena = ConeArena::default();
        let mut interner = ArenaInterner::default();
        let st = |i: u32| ConeState {
            producer: 0,
            routine: Arc::from("R"),
            t: TempState::Known(false),
            reqs: vec![(i, true)],
            seed: true,
            dist: 0,
            links: 0..0,
        };
        for i in 0..u32::from(u16::MAX) {
            arena.push_state(st(i), [], &mut interner);
        }
        assert_eq!(
            arena.reqs_of(arena.states.len() - 1),
            [(u32::from(u16::MAX) - 1, true)]
        );
        let past = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            arena.push_state(st(u32::from(u16::MAX)), [], &mut interner);
        }));
        assert!(past.is_err(), "the 65,536th distinct list must not wrap");
    }

    /// A raw direct insert on `owner`, parameter-dependent on param 0.
    fn producer(owner: &str) -> Producer {
        let fact = CapabilityFact {
            subject: owner.to_string(),
            op: "insert",
            resource_kind: "table",
            resource_id: Some("app/Table/1".to_string()),
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: Some(format!("{owner}/op1")),
            witness_callsite_id: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Table {
                record_variable_id: None,
                temp_state: Some(pd_ts_pd(0)),
                op_subtype: None,
            }),
        };
        Producer {
            operation_id: format!("{owner}/op1"),
            fact: Arc::new(fact),
            owner: Arc::from(owner),
        }
    }

    fn graph(edges: Vec<(&str, TypedOutEdge)>) -> TypedEdgeGraph {
        let mut outgoing: HashMap<String, Vec<TypedOutEdge>> = HashMap::new();
        let mut nodes: BTreeSet<String> = BTreeSet::new();
        for (from, e) in edges {
            nodes.insert(from.to_string());
            nodes.insert(e.to.clone());
            outgoing.entry(from.to_string()).or_default().push(e);
        }
        for list in outgoing.values_mut() {
            list.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
        }
        TypedEdgeGraph {
            nodes: nodes.into_iter().collect(),
            outgoing,
            unresolved_sources: BTreeSet::new(),
        }
    }

    /// Final panel F2-2: both buckets print `kind=exact`, so their allocation
    /// counts reach every allocation their bytes do: each producer's fact
    /// strings, each edge's strings, each rep's fact strings.
    #[test]
    fn tallies_count_every_owned_allocation() {
        let p = producer("A");
        let fact = Arc::clone(&p.fact);
        let arena = ConeArena {
            producers: vec![p],
            edges: vec![edge("direct-call", Some("cs1"), "B")],
            ..Default::default()
        };
        // producers buffer; owner Arc; operation_id; fact Arc; the fact's
        // subject, resource_id and witness_operation_id (its temp-state kind is
        // a 4-byte word since ENG-96, no allocation); edges buffer; the edge's
        // to, kind, callsite and sort_key.
        assert_eq!(arena_tally(&arena).allocs, 12);
        let names: HashSet<Arc<str>> = HashSet::from([Arc::from("A")]);
        let reps = HashMap::from([((0, TempState::Unknown), fact)]);
        // one name; the names table; the reps table; the rep Arc and its
        // fact's three strings. `resolved` is empty and holds no table.
        assert_eq!(working_tally(&HashMap::new(), &names, &reps).allocs, 7);
    }

    #[test]
    fn cross_edge_pd_maps_only_pd() {
        let real = caller_passing("C", "cs1", pd_ts_known(false));
        let temp = caller_passing("C", "cs1", pd_ts_known(true));
        let e = edge("direct-call", Some("cs1"), "H");
        // A known state transfers unchanged, whatever the argument.
        assert_eq!(
            cross_edge(
                &TempState::Known(true),
                &[],
                &e,
                Some(&real),
                None,
                None,
                &[]
            ),
            Some((TempState::Known(true), vec![]))
        );
        // PD(0) takes the temp state of the argument the caller passes.
        assert_eq!(
            cross_edge(
                &TempState::ParameterDependent(0),
                &[],
                &e,
                Some(&temp),
                None,
                None,
                &[]
            ),
            Some((TempState::Known(true), vec![]))
        );
    }

    #[test]
    fn cross_edge_other_kind_is_unknown() {
        let temp = caller_passing("C", "cs1", pd_ts_known(true));
        let e = edge("object-run-resolved", Some("cs1"), "H");
        assert_eq!(
            cross_edge(
                &TempState::ParameterDependent(0),
                &[],
                &e,
                Some(&temp),
                None,
                None,
                &[]
            ),
            Some((TempState::Unknown, vec![]))
        );
    }

    /// #107 row 13 (Design 1): one parameter mapping, quotes ignored. A
    /// subscriber whose parameter name is `"Rec"` (quoted, as an ABI-derived
    /// name can be) re-anchors its guard on the publisher's `Rec`, exactly as
    /// `event_param_temp_state` already binds it. Hand-stated: publisher
    /// param 0 `Rec` is a usable guard parameter in the caller frame; the
    /// subscriber requires its param 0 to be true.
    #[test]
    fn carry_reqs_event_dispatch_ignores_quotes_in_parameter_names() {
        let mut publisher = pd_routine("Pub");
        publisher.parameters = vec![param(0, "Rec")];
        let mut subscriber = pd_routine("Sub");
        subscriber.parameters = vec![param(0, "\"Rec\"")];
        let e = edge("event-dispatch", None, "Sub");
        let frame = FrameGuards {
            usable: vec![0],
            by_site: HashMap::new(),
        };
        assert_eq!(
            carry_reqs(
                &[(0, true)],
                &e,
                Some(&publisher),
                Some(&subscriber),
                Some(&frame),
                &[]
            ),
            Some(vec![(0, true)]),
            "the quoted subscriber name must bind to the publisher's Rec"
        );
    }

    /// An event subscriber's parameters are the publisher's BY NAME, not by
    /// position.
    #[test]
    fn cross_edge_event_dispatch_maps_by_name() {
        let mut publisher = pd_routine("Pub");
        publisher.parameters = vec![param(0, "A"), param(1, "B")];
        for (i, ts) in [(0, pd_ts_known(false)), (1, pd_ts_pd(1))] {
            publisher.record_variables.push(std::sync::Arc::new(
                crate::program::model::workspace::ModelRecordVariable {
                    id: format!("rv{i}").into(),
                    name: if i == 0 { "A" } else { "B" }.to_string(),
                    table_name: Some("Item".into()),
                    table_id: None,
                    is_parameter: true,
                    parameter_index: Some(i),
                    temp_state: ts,
                    scope: Some("parameter".into()),
                    is_receiver: false,
                    is_implicit_rec: false,
                },
            ));
        }
        let mut subscriber = pd_routine("Sub");
        subscriber.parameters = vec![param(0, "B"), param(1, "A")];
        let e = edge("event-dispatch", None, "Sub");
        // Subscriber PD(0) is `B`, the publisher's param 1 (itself PD(1)).
        assert_eq!(
            cross_edge(
                &TempState::ParameterDependent(0),
                &[],
                &e,
                Some(&publisher),
                Some(&subscriber),
                None,
                &[]
            ),
            Some((TempState::ParameterDependent(1), vec![]))
        );
    }

    #[test]
    fn cross_edge_drops_on_contradiction() {
        let mut c = caller_passing("C", "cs1", pd_ts_known(false));
        c.call_sites[0].argument_texts = vec!["false".to_string()];
        let e = edge("direct-call", Some("cs1"), "H");
        assert_eq!(
            cross_edge(
                &TempState::Known(false),
                &[(0, true)],
                &e,
                Some(&c),
                None,
                None,
                &[]
            ),
            None
        );
    }

    /// An `implicit-trigger` edge from `C` to `T`, fired by `C`'s op `op`.
    fn trigger_edge(op: &str) -> TypedOutEdge {
        TypedOutEdge::new(
            "T".to_string(),
            "implicit-trigger".to_string(),
            None,
            None,
            Some(op.to_string()),
        )
    }

    /// `C` with one Validate op per `(op id, temp state)`.
    fn caller_with_ops(ops: &[(&str, crate::program::body::features::PTempState)]) -> ModelRoutine {
        let mut c = pd_routine("C");
        for (id, ts) in ops {
            c.record_operations
                .push(pd_record_op(id, "Validate", "app/Table/1", ts.clone()));
        }
        c
    }

    /// #96 D3.3: a trigger's `Rec` (PD(receiver)) binds to the FIRING op's own
    /// temp state in the caller's frame, per op; anything else is Unknown, and
    /// the caller's guards are dropped across the trigger edge.
    #[test]
    fn cross_edge_implicit_trigger_binds_the_firing_op() {
        let c = caller_with_ops(&[
            ("C/op1", pd_ts_known(true)),
            ("C/op2", pd_ts_known(false)),
            ("C/op3", pd_ts_pd(1)),
        ]);
        let rec = TempState::ParameterDependent(RECEIVER_PARAM_INDEX);
        let cross = |t: &TempState, reqs: &[Req], op: &str| {
            cross_edge(t, reqs, &trigger_edge(op), Some(&c), None, None, &[])
        };
        assert_eq!(
            cross(&rec, &[], "C/op1"),
            Some((TempState::Known(true), vec![]))
        );
        assert_eq!(
            cross(&rec, &[], "C/op2"),
            Some((TempState::Known(false), vec![]))
        );
        assert_eq!(
            cross(&rec, &[], "C/op3"),
            Some((TempState::ParameterDependent(1), vec![]))
        );
        assert_eq!(
            cross(&rec, &[], "C/op9"),
            Some((TempState::Unknown, vec![]))
        );
        assert_eq!(
            cross(&TempState::ParameterDependent(0), &[], "C/op1"),
            Some((TempState::Unknown, vec![]))
        );
        assert_eq!(
            cross(&TempState::Known(false), &[(0, true)], "C/op1"),
            Some((TempState::Known(false), vec![])),
            "a trigger edge drops the callee's guards"
        );
    }

    /// #96 D2: two ops of one caller that fire one trigger are two edges, so a
    /// state reached through both keeps a link per op (the link dedup is by
    /// sort key; without the op id in it the two would collapse).
    #[test]
    fn solve_keeps_a_link_per_trigger_op() {
        let c = caller_with_ops(&[("C/op1", pd_ts_known(false)), ("C/op2", pd_ts_known(false))]);
        let t = pd_routine("T");
        let g = graph(vec![
            ("C", trigger_edge("C/op2")),
            ("C", trigger_edge("C/op1")),
        ]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("T", &t)].into();
        let mut p = producer("T");
        Arc::make_mut(&mut p.fact).extra = Some(CapabilityExtra::Table {
            record_variable_id: None,
            temp_state: Some(pd_ts_pd(RECEIVER_PARAM_INDEX)),
            op_subtype: None,
        });
        let (arena, resolved) = solve(vec![p], &g, &by_id, &HashMap::new());
        let at_c = &arena.by_routine["C"];
        assert_eq!(at_c.len(), 1, "both ops give one Known(false) state");
        let s = &arena.states[at_c[0]];
        assert_eq!(s.t, TempState::Known(false));
        let ops: Vec<&str> = arena
            .links_of(at_c[0])
            .iter()
            .map(|l| arena.edges[l.edge()].operation_id.as_deref().unwrap())
            .collect();
        assert_eq!(ops, vec!["C/op1", "C/op2"]);
        assert_eq!(
            resolved["C"][0].first_hop.operation_id.as_deref(),
            Some("C/op1")
        );
    }

    /// A cycle that forwards the `var` parameter ends with ONE state per
    /// routine (the same tuple is never pushed twice). This pins
    /// the state-level dedup, not termination as such.
    #[test]
    fn solve_cycle_has_one_state_per_tuple() {
        let a = caller_passing("A", "a1", pd_ts_pd(0));
        let b = caller_passing("B", "b1", pd_ts_pd(0));
        let g = graph(vec![
            ("A", edge("direct-call", Some("a1"), "B")),
            ("B", edge("direct-call", Some("b1"), "A")),
        ]);
        let by_id: HashMap<&str, &ModelRoutine> = [("A", &a), ("B", &b)].into();
        let (arena, resolved) = solve(vec![producer("A")], &g, &by_id, &HashMap::new());
        for r in ["A", "B"] {
            let ts: Vec<&TempState> = arena.by_routine[r]
                .iter()
                .map(|&s| &arena.states[s].t)
                .collect();
            assert_eq!(ts, vec![&TempState::ParameterDependent(0)], "{r}");
        }
        assert!(arena.states[arena.by_routine["A"][0]].seed);
        assert_eq!(resolved["B"].len(), 1);
        assert!(!resolved.contains_key("A"), "the seed is not an entry");
    }

    /// One caller with two call sites into the producer's owner: ONE state,
    /// two links, in edge order.
    #[test]
    fn solve_keeps_all_links() {
        let mut c = caller_passing("C", "cs2", pd_ts_known(true));
        c.call_sites.push(pd_call_site(
            "cs1",
            "H",
            vec![pd_arg_binding(0, Some(pd_ts_known(true)))],
        ));
        let h = pd_routine("H");
        let g = graph(vec![
            ("C", edge("direct-call", Some("cs2"), "H")),
            ("C", edge("direct-call", Some("cs1"), "H")),
        ]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let frames: HashMap<String, FrameGuards> = HashMap::new();
        let (arena, resolved) = solve(vec![producer("H")], &g, &by_id, &frames);
        let at_c = &arena.by_routine["C"];
        assert_eq!(at_c.len(), 1);
        let s = &arena.states[at_c[0]];
        assert_eq!(s.t, TempState::Known(true));
        let sites: Vec<&str> = arena
            .links_of(at_c[0])
            .iter()
            .map(|l| arena.edges[l.edge()].callsite.as_deref().unwrap())
            .collect();
        assert_eq!(sites, vec!["cs1", "cs2"]);
        let entry = &resolved["C"][0];
        assert_eq!(entry.dist, 1);
        assert_eq!(entry.first_hop.callsite.as_deref(), Some("cs1"));
    }

    /// D1.4 sharing: two producers reached across the SAME graph edge store
    /// that edge ONCE (`ConeArena::edges`), both links index it, and each
    /// entry's `first_hop` is the graph's own edge, not a copy.
    #[test]
    fn solve_stores_each_crossed_edge_once() {
        let c = caller_passing("C", "cs1", pd_ts_known(true));
        let h = pd_routine("H");
        let g = graph(vec![("C", edge("direct-call", Some("cs1"), "H"))]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let mut second = producer("H");
        second.operation_id = "H/op2".to_string();
        let (arena, resolved) = solve(vec![producer("H"), second], &g, &by_id, &HashMap::new());
        assert_eq!(arena.by_routine["C"].len(), 2, "one state per producer");
        assert_eq!(arena.edges.len(), 1, "the crossed edge is stored once");
        let links: Vec<usize> = arena.by_routine["C"]
            .iter()
            .flat_map(|&s| arena.links_of(s).iter())
            .map(ArenaLink::edge)
            .collect();
        assert_eq!(links, vec![0, 0]);
        assert_eq!(arena.edges[0].sort_key, g.outgoing["C"][0].sort_key);
        assert_eq!(resolved["C"].len(), 2);
        for e in &resolved["C"] {
            assert!(std::ptr::eq(e.first_hop, &g.outgoing["C"][0]));
        }
    }

    /// `frames` entry for `id`: usable guard params and `site -> reqs`.
    fn frame(id: &str, usable: &[u32], sites: &[(&str, Vec<Req>)]) -> (String, FrameGuards) {
        (
            id.to_string(),
            FrameGuards {
                usable: usable.to_vec(),
                by_site: sites
                    .iter()
                    .map(|(s, r)| (s.to_string(), r.clone()))
                    .collect(),
            },
        )
    }

    /// States of `routine`, as `(t, reqs)`.
    fn states_at(arena: &ConeArena, routine: &str) -> Vec<(TempState, Vec<Req>)> {
        arena
            .by_routine
            .get(routine)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|&s| (arena.states[s].t.clone(), arena.reqs_of(s).to_vec()))
            .collect()
    }

    /// Guard step: the seed carries the producer's own site requirements,
    /// read through the OWNER's frame.
    #[test]
    fn solve_seed_takes_site_reqs_from_the_owner_frame() {
        let c = caller_passing("C", "cs1", pd_ts_known(true));
        let h = pd_routine("H");
        let g = graph(vec![("C", edge("direct-call", Some("cs1"), "H"))]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let frames: HashMap<String, FrameGuards> =
            [frame("H", &[], &[("H/op1", vec![(1, true)])])].into();
        let (arena, _) = solve(vec![producer("H")], &g, &by_id, &frames);
        assert!(arena.states[0].seed);
        assert_eq!(arena.reqs_of(0), [(1, true)]);
    }

    /// ENG-104: a REUSED producer's guarded state keeps its requirements through the
    /// incremental copy, and the arena comparator sees them (it reads `logical_lines`; a
    /// state's Debug holds only a table index). No other reuse test has a guarded state (they
    /// solve with no frames). DISCRIMINATION: a copy that drops `reqs` fails this.
    #[test]
    fn a_reused_producers_guarded_state_keeps_its_requirements() {
        let c = caller_passing("C", "cs1", pd_ts_known(true));
        let h = pd_routine("H");
        let routines = vec![c.clone(), h.clone()];
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let g = graph(vec![("C", edge("direct-call", Some("cs1"), "H"))]);
        let frames: HashMap<String, FrameGuards> =
            [frame("H", &[], &[("H/op1", vec![(1, true)])])].into();
        let digests = crate::engine::l4::capability_cone::pd_input_digests(&g, &routines, &frames);
        let (old, _) = solve(vec![producer("H")], &g, &by_id, &frames);
        assert!(
            (0..old.states.len()).any(|ix| !old.reqs_of(ix).is_empty()),
            "precondition: the old arena has a guarded state"
        );
        let reuse = PdReuse {
            old: &old,
            old_digests: &digests,
            new_digests: &digests,
        };
        let (a, r, report) = solve_seeded(vec![producer("H")], &g, &by_id, &frames, Some(&reuse));
        assert_eq!(
            report.reused, 1,
            "precondition: the producer is copied, not re-solved"
        );
        let (full, full_r) = solve(vec![producer("H")], &g, &by_id, &frames);
        assert_eq!(arena_bytes(&a, &r), arena_bytes(&full, &full_r));
    }

    /// Guard step: the caller's requirements for the call site (`edge_reqs`)
    /// are conjoined into the caller's state.
    #[test]
    fn solve_conjoins_the_call_site_guard_of_the_caller() {
        let c = caller_passing("C", "cs1", pd_ts_known(true));
        let h = pd_routine("H");
        let g = graph(vec![("C", edge("direct-call", Some("cs1"), "H"))]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let frames: HashMap<String, FrameGuards> =
            [frame("C", &[0], &[("cs1", vec![(0, true)])])].into();
        let (arena, _) = solve(vec![producer("H")], &g, &by_id, &frames);
        assert_eq!(
            states_at(&arena, "C"),
            vec![(TempState::Known(true), vec![(0, true)])]
        );
    }

    /// Guard step: a callee requirement is re-anchored on the caller's guard
    /// parameter, which needs the CALLER's frame (`usable`) in `cross_edge`.
    #[test]
    fn solve_passes_the_caller_frame_to_the_guard_step() {
        let mut c = caller_passing("C", "cs1", pd_ts_known(true));
        c.call_sites[0].argument_bindings[0].source_kind = "parameter".into();
        c.call_sites[0].argument_bindings[0].source_parameter_index = Some(2);
        let h = pd_routine("H");
        let g = graph(vec![("C", edge("direct-call", Some("cs1"), "H"))]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let frames: HashMap<String, FrameGuards> = [
            frame("H", &[], &[("H/op1", vec![(0, true)])]),
            frame("C", &[2], &[]),
        ]
        .into();
        let (arena, _) = solve(vec![producer("H")], &g, &by_id, &frames);
        let reqs: Vec<Vec<Req>> = states_at(&arena, "C").into_iter().map(|s| s.1).collect();
        assert_eq!(reqs, vec![vec![(2, true)]]);
    }

    /// Guard step: a transition an argument contradicts is dropped, not kept
    /// with the requirement forgotten.
    #[test]
    fn solve_drops_a_contradicted_transition() {
        let mut c = caller_passing("C", "cs1", pd_ts_known(true));
        c.call_sites[0].argument_texts = vec!["false".to_string()];
        let h = pd_routine("H");
        let g = graph(vec![("C", edge("direct-call", Some("cs1"), "H"))]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("H", &h)].into();
        let frames: HashMap<String, FrameGuards> =
            [frame("H", &[], &[("H/op1", vec![(0, true)])])].into();
        let (arena, resolved) = solve(vec![producer("H")], &g, &by_id, &frames);
        assert!(states_at(&arena, "C").is_empty());
        assert!(!resolved.contains_key("C"));
    }

    /// No state stops (R1-F12): a known state keeps propagating, so a guard
    /// two hops up still applies to it.
    #[test]
    fn solve_known_state_still_picks_up_a_guard_higher_up() {
        let c = caller_passing("C", "cs1", pd_ts_known(true));
        let d = caller_passing("D", "d1", pd_ts_known(true));
        let h = pd_routine("H");
        let g = graph(vec![
            ("C", edge("direct-call", Some("cs1"), "H")),
            ("D", edge("direct-call", Some("d1"), "C")),
        ]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("D", &d), ("H", &h)].into();
        let frames: HashMap<String, FrameGuards> =
            [frame("D", &[0], &[("d1", vec![(0, true)])])].into();
        let (arena, _) = solve(vec![producer("H")], &g, &by_id, &frames);
        assert_eq!(
            states_at(&arena, "D"),
            vec![(TempState::Known(true), vec![(0, true)])]
        );
    }

    /// #96 review CR3: the CALLER's guard on the record op that fires a trigger
    /// is conjoined into the caller's state, as for a call site. The op ids are
    /// not positional (`C/op1` is a `Commit`), so the op lookup is pinned too.
    #[test]
    fn solve_conjoins_the_caller_guard_on_the_firing_op() {
        let c = caller_with_ops(&[("C/op0", pd_ts_known(true)), ("C/op2", pd_ts_known(false))]);
        let t = pd_routine("T");
        let g = graph(vec![("C", trigger_edge("C/op2"))]);
        let by_id: HashMap<&str, &ModelRoutine> = [("C", &c), ("T", &t)].into();
        let mut p = producer("T");
        Arc::make_mut(&mut p.fact).extra = Some(CapabilityExtra::Table {
            record_variable_id: None,
            temp_state: Some(pd_ts_pd(RECEIVER_PARAM_INDEX)),
            op_subtype: None,
        });
        let frames: HashMap<String, FrameGuards> =
            [frame("C", &[0], &[("C/op2", vec![(0, false)])])].into();
        let (arena, _) = solve(vec![p], &g, &by_id, &frames);
        assert_eq!(
            states_at(&arena, "C"),
            vec![(TempState::Known(false), vec![(0, false)])]
        );
    }

    // ----- Stage 1b: the canonical arena (T-arena-canon) -----

    /// Every index of `arena` and `resolved` as text: two solves print the same
    /// only if their storage is the same, index for index, and their resolved
    /// entries (state, dist, first hop, rep) are the same in the same order.
    fn arena_bytes(arena: &ConeArena, resolved: &ResolvedByRoutine) -> String {
        let mut s = String::new();
        for p in &arena.producers {
            s += &format!("P {}|{} {:?}\n", p.owner, p.operation_id, p.fact);
        }
        for e in &arena.edges {
            s += &format!("E {e:?}\n");
        }
        // ENG-104: states and links through `logical_lines`, which resolves every index (a
        // state's Debug holds table indices, so a wrong requirement list or a link moved to
        // another state would print the same; Fable, ENG-104 review).
        for line in arena.logical_lines() {
            s += &format!("S {line}\n");
        }
        let mut by: Vec<_> = arena.by_routine.iter().collect();
        by.sort();
        s += &format!("B {by:?}\n");
        let mut rs: Vec<_> = resolved.iter().collect();
        rs.sort_by(|a, b| a.0.cmp(b.0));
        for (r, es) in rs {
            for e in es {
                s += &format!(
                    "R {r} state={} dist={} hop={:?} rep={:?}\n",
                    e.state, e.dist, e.first_hop, e.rep
                );
            }
        }
        s
    }

    /// The canonical form's invariants, read off the arena alone: every rank
    /// strictly increasing, every reference pointing where its identity says,
    /// `by_routine` and the resolved entries exactly the states of each routine
    /// in rank order, each first hop the lowest-ranked shortest link.
    fn assert_canonical(arena: &ConeArena, resolved: &ResolvedByRoutine) {
        use std::cmp::Ordering::Less;
        for w in arena.producers.windows(2) {
            assert_eq!(producer_cmp(&w[0], &w[1]), Less, "producers out of rank");
        }
        // An edge's `from`: the routine of every state whose link crosses it.
        let mut from: Vec<Option<&str>> = vec![None; arena.edges.len()];
        for (ix, st) in arena.states.iter().enumerate() {
            let routine: &str = arena.routine_of(ix);
            for l in arena.links_of(ix) {
                let f = from[l.edge()].get_or_insert(routine);
                assert_eq!(*f, routine, "an edge has one `from`");
                assert_eq!(
                    arena.edges[l.edge()].to,
                    &**arena.routine_of(l.callee_state()),
                    "link edge → callee"
                );
                assert_eq!(
                    arena.states[l.callee_state()].producer(),
                    st.producer(),
                    "a link stays in one producer"
                );
            }
            let links = arena.links_of(ix);
            for w in links.windows(2) {
                assert!(
                    (w[0].edge(), w[0].callee_state()) < (w[1].edge(), w[1].callee_state()),
                    "links out of rank or duplicated"
                );
            }
        }
        for i in 1..arena.edges.len() {
            let (a, b) = (from[i - 1].unwrap(), from[i].unwrap());
            assert_eq!(
                edge_cmp((a, &arena.edges[i - 1]), (b, &arena.edges[i])),
                Less,
                "edges out of rank"
            );
        }
        let key = |ix: StateIx| {
            let s = &arena.states[ix];
            (
                s.producer(),
                s.dist(),
                Arc::clone(arena.routine_of(ix)),
                s.t.clone(),
                arena.reqs_of(ix).to_vec(),
            )
        };
        for ix in 1..arena.states.len() {
            assert!(key(ix - 1) < key(ix), "states out of rank");
        }
        let mut by: HashMap<&str, Vec<StateIx>> = HashMap::new();
        for ix in 0..arena.states.len() {
            by.entry(arena.routine_of(ix)).or_default().push(ix);
        }
        assert_eq!(by.len(), arena.by_routine.len());
        for (r, ixs) in &by {
            assert_eq!(&arena.by_routine[*r], ixs, "by_routine of {r}");
            let own: Vec<StateIx> = ixs
                .iter()
                .copied()
                .filter(|&s| !arena.states[s].seed)
                .collect();
            let got: Vec<StateIx> = resolved
                .get(*r)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|e| e.state)
                .collect();
            assert_eq!(got, own, "resolved entries of {r}");
        }
        for es in resolved.values() {
            for e in es {
                let st = &arena.states[e.state];
                assert_eq!(e.dist, st.dist());
                let first = arena
                    .links_of(e.state)
                    .iter()
                    .find(|l| arena.states[l.callee_state()].dist() + 1 == st.dist())
                    .unwrap();
                assert_eq!(
                    format!("{:?}", e.first_hop),
                    format!("{:?}", arena.edges[first.edge()]),
                    "first hop"
                );
            }
        }
    }

    use super::test_shuffle::shuffled;

    /// T-arena-canon (a) on corpus apps (every fixture whose arena the stage-1b
    /// change reordered): with the cone's producers permuted
    /// ([`super::test_shuffle`]), the finalized arena's logical lines (storage
    /// order included) and the rendered digest (its witnesses and `via_paths`
    /// walk the arena) are the same bytes as unpermuted.
    #[test]
    fn corpus_arena_and_witnesses_are_independent_of_producer_order() {
        use super::test_shuffle::{LOCK, SEED};
        use std::sync::atomic::Ordering::SeqCst;
        let _guard = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let mut producers_seen = 0usize;
        for ws in [
            "ws-d37",
            "ws-d40",
            "ws-d65",
            "ws-event-chains",
            "ws-event-multi-sub-overlap",
            "ws-explain",
            "ws-explain-calls",
            "ws-path-facts",
        ] {
            let model =
                crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(
                    &corpus.join(ws),
                )
                .expect("the corpus model builds");
            let render = || {
                let base = crate::engine::l4::capability_cone::build_r3a3_source_only_base(&model);
                let digest = crate::engine::l5::digest::compute_digest_effects(&model);
                (
                    base.pd_solution.producers.len(),
                    format!(
                        "{}\n{digest:?}",
                        base.pd_solution.logical_lines().join("\n")
                    ),
                )
            };
            SEED.store(0, SeqCst);
            let (n, want) = render();
            producers_seen += usize::from(n > 1);
            for seed in 1..=6 {
                SEED.store(seed, SeqCst);
                let got = render().1;
                SEED.store(0, SeqCst);
                assert!(
                    got == want,
                    "{ws}: seed {seed} changed the arena or the digest"
                );
            }
        }
        assert!(
            producers_seen >= 4,
            "the fixtures must carry several producers"
        );
    }

    /// A graph whose out-edge lists keep the given order (the solve must not
    /// rely on them being sorted).
    fn graph_as_given(edges: Vec<(&str, TypedOutEdge)>) -> TypedEdgeGraph {
        let mut outgoing: HashMap<String, Vec<TypedOutEdge>> = HashMap::new();
        let mut nodes: BTreeSet<String> = BTreeSet::new();
        for (from, e) in edges {
            nodes.insert(from.to_string());
            nodes.insert(e.to.clone());
            outgoing.entry(from.to_string()).or_default().push(e);
        }
        TypedEdgeGraph {
            nodes: nodes.into_iter().collect(),
            outgoing,
            unresolved_sources: BTreeSet::new(),
        }
    }

    /// `id` with one call site per `(site, callee param 0's argument)`.
    fn calling(
        id: &str,
        sites: &[(&str, crate::program::body::features::PTempState)],
    ) -> ModelRoutine {
        let mut r = pd_routine(id);
        for (cs, arg) in sites {
            r.call_sites.push(pd_call_site(
                cs,
                "Callee",
                vec![pd_arg_binding(0, Some(arg.clone()))],
            ));
        }
        r
    }

    /// T-arena-canon (a), hand-stated: four producers (three at one owner,
    /// whose ops `op1`, `op2`, `op10` order differently as strings), a cycle,
    /// a diamond, two states of one routine with different `t`, two links into
    /// one state across different edges, and one edge present twice in the
    /// graph. Whatever the order of the producers and of the graph's edges,
    /// the finalized arena and every resolved entry are the same bytes.
    #[test]
    fn solve_is_independent_of_input_order() {
        let routines = [
            calling(
                "C",
                &[
                    ("cs1", pd_ts_known(true)),
                    ("cs2", pd_ts_pd(0)),
                    ("cs3", pd_ts_pd(0)),
                ],
            ),
            calling("D", &[("d1", pd_ts_known(false)), ("d2", pd_ts_pd(0))]),
            calling("E", &[("e1", pd_ts_pd(0)), ("e2", pd_ts_known(true))]),
            calling("A", &[("a1", pd_ts_pd(0)), ("a2", pd_ts_pd(0))]),
            calling("B", &[("b1", pd_ts_pd(0))]),
            pd_routine("G"),
            pd_routine("H"),
        ];
        let by_id: HashMap<&str, &ModelRoutine> =
            routines.iter().map(|r| (r.id.as_str(), r)).collect();
        let edges = vec![
            ("C", edge("direct-call", Some("cs1"), "H")),
            ("C", edge("direct-call", Some("cs2"), "H")),
            // One graph edge twice: one arena edge, one link.
            ("C", edge("direct-call", Some("cs2"), "H")),
            ("C", edge("direct-call", Some("cs3"), "G")),
            ("D", edge("direct-call", Some("d1"), "C")),
            ("D", edge("direct-call", Some("d2"), "G")),
            ("E", edge("direct-call", Some("e1"), "D")),
            ("E", edge("direct-call", Some("e2"), "C")),
            ("A", edge("direct-call", Some("a1"), "B")),
            ("A", edge("direct-call", Some("a2"), "H")),
            ("B", edge("direct-call", Some("b1"), "A")),
        ];
        let producers = || {
            let mut out = vec![producer("H"), producer("G")];
            for op in ["H/op10", "H/op2"] {
                let mut p = producer("H");
                p.operation_id = op.to_string();
                Arc::make_mut(&mut p.fact).witness_operation_id = Some(op.to_string());
                out.push(p);
            }
            out
        };
        let frames: HashMap<String, FrameGuards> = HashMap::new();
        let g = graph_as_given(edges.clone());
        let (arena, resolved) = solve(producers(), &g, &by_id, &frames);
        assert_canonical(&arena, &resolved);
        let want = arena_bytes(&arena, &resolved);
        // The fixture exercises what it claims.
        let ops: Vec<&str> = arena
            .producers
            .iter()
            .map(|p| p.operation_id.as_str())
            .collect();
        assert_eq!(
            ops,
            ["G/op1", "H/op1", "H/op2", "H/op10"],
            "op ids rank by ordinal"
        );
        assert_eq!(arena.edges.len(), 10, "the doubled edge is one arena edge");
        assert!(states_at(&arena, "C").len() >= 2 && states_at(&arena, "D").len() >= 2);
        for seed in 1..=24 {
            let g = graph_as_given(shuffled(edges.clone(), seed));
            let (a, r) = solve(shuffled(producers(), seed + 100), &g, &by_id, &frames);
            assert_canonical(&a, &r);
            assert_eq!(arena_bytes(&a, &r), want, "seed {seed}");
        }
    }

    /// T-arena-canon (b), design r6 §6.10: two distinct INTERNAL routine ids
    /// sharing one STABLE id (the internal key carries `routine_kind`, the
    /// stable id does not), both reached from one producer with equal `dist`,
    /// `t` and `reqs`. Both states survive and rank by internal id, whatever
    /// the input order. The callsite ids are chosen so the solve DISCOVERS `X2`
    /// first (`a` sorts before `b` in the incoming order): only the internal-id
    /// rank puts `X1` first.
    #[test]
    fn solve_keeps_two_routines_that_share_a_stable_id() {
        let mut x1 = calling("app/X1", &[("b", pd_ts_known(true))]);
        let mut x2 = calling("app/X2", &[("a", pd_ts_known(true))]);
        x1.kind = "procedure".to_string();
        x2.kind = "trigger".to_string();
        x1.stable_routine_id = "app:Codeunit:1#shared".to_string();
        x2.stable_routine_id = x1.stable_routine_id.clone();
        let h = pd_routine("H");
        let by_id: HashMap<&str, &ModelRoutine> =
            [("app/X1", &x1), ("app/X2", &x2), ("H", &h)].into();
        let edges = vec![
            ("app/X1", edge("direct-call", Some("b"), "H")),
            ("app/X2", edge("direct-call", Some("a"), "H")),
        ];
        let frames: HashMap<String, FrameGuards> = HashMap::new();
        let mut want: Option<String> = None;
        for seed in 0..=8 {
            let g = graph_as_given(shuffled(edges.clone(), seed));
            let (arena, resolved) = solve(vec![producer("H")], &g, &by_id, &frames);
            assert_canonical(&arena, &resolved);
            let routines: Vec<&str> = (0..arena.states.len())
                .map(|ix| &**arena.routine_of(ix))
                .collect();
            assert_eq!(routines, ["H", "app/X1", "app/X2"], "seed {seed}");
            let (s1, s2) = (&arena.states[1], &arena.states[2]);
            assert_eq!((s1.dist, &s1.t, &s1.reqs), (s2.dist, &s2.t, &s2.reqs));
            assert_eq!(resolved["app/X1"].len(), 1);
            assert_eq!(resolved["app/X2"].len(), 1);
            let bytes = arena_bytes(&arena, &resolved);
            assert_eq!(
                want.get_or_insert_with(|| bytes.clone()),
                &bytes,
                "seed {seed}"
            );
        }
    }

    #[test]
    fn op_id_cmp_orders_by_ordinal_and_stays_total() {
        use std::cmp::Ordering::*;
        assert_eq!(op_id_cmp("r/op8", "r/op10"), Less);
        assert_eq!(op_id_cmp("r/op10", "r/op10"), Equal);
        assert_eq!(op_id_cmp("q/op10", "r/op1"), Less, "routine first");
        assert_eq!(op_id_cmp("r/op01", "r/op1"), Less, "one ordinal, two ids");
        assert_eq!(
            op_id_cmp("r/opx", "r/op1"),
            Greater,
            "other shapes as strings"
        );
    }

    /// One revision's solve inputs for the reuse tests: rows, edges,
    /// producers.
    struct Rev {
        routines: Vec<ModelRoutine>,
        edges: Vec<(&'static str, TypedOutEdge)>,
        producers: Vec<Producer>,
    }

    /// A solve kept as the next one's seed: its arena and digests.
    type Kept = (ConeArena, HashMap<String, [u8; 32]>);

    impl Rev {
        /// The full solve's bytes, the reused solve's (seeded by `prev`), the
        /// reuse report and the reused solve kept.
        fn solve_both(&self, prev: Option<&Kept>) -> (String, String, PdSolveReport, Kept) {
            let by_id: HashMap<&str, &ModelRoutine> =
                self.routines.iter().map(|r| (r.id.as_str(), r)).collect();
            let frames: HashMap<String, FrameGuards> = HashMap::new();
            let g = graph_as_given(self.edges.clone());
            let digests =
                crate::engine::l4::capability_cone::pd_input_digests(&g, &self.routines, &frames);
            let (full, full_r) = solve(self.producers.clone(), &g, &by_id, &frames);
            let want = arena_bytes(&full, &full_r);
            let reuse = prev.map(|(old, old_digests)| PdReuse {
                old,
                old_digests,
                new_digests: &digests,
            });
            let (a, r, report) =
                solve_seeded(self.producers.clone(), &g, &by_id, &frames, reuse.as_ref());
            assert_canonical(&a, &r);
            let got = arena_bytes(&a, &r);
            drop(r);
            (want, got, report, (a, digests))
        }
    }

    /// Design §6.10 "Producers" (T-pd-out, T-arena-canon "incremental after
    /// insertion/deletion equals cold"): a chain A → C → P where P inserts
    /// into its parameter (a producer) and a second, unrelated producer Q
    /// called by B. Each edit below is solved with the previous revision's
    /// arena as the seed; the reused arena equals a full solve's, byte for
    /// byte, and exactly the producers the rule names are re-solved:
    /// - C's argument changes from a physical to a temporary record (C is Δ
    ///   and reaches P): P re-solved, Q copied, and A's state changes too
    ///   (the producer solve carries it, whatever the cone does);
    /// - a new caller X → C (X has no old state: only the NEW-graph
    ///   reachability catches it);
    /// - C stops calling P (C had a state of P: only the OLD arena catches
    ///   it; C no longer reaches P in the new graph);
    /// - no edit: everything copied.
    ///
    /// DISCRIMINATION (2026-11-02, break with Edit, run, revert, run):
    /// starting the reachability with an empty set instead of Δ fails "new
    /// caller: equals full" (X's state is missing); skipping the old-arena
    /// hits (`old_hit` left empty) fails the removed-edge step at the copy's
    /// debug assertion "a reused producer's edge is missing from the graph"
    /// (C's stale link crosses an edge the graph no longer has; a release
    /// build would fall back to solving that producer afresh, so the rule and
    /// the fallback both guard this shape).
    #[test]
    fn reused_producer_states_equal_a_full_solve() {
        fn pass(id: &str, cs: &str, temp: bool) -> ModelRoutine {
            // The argument: the caller's own parameter 0 (physical through
            // the chain), or a temporary record.
            let arg = if temp { pd_ts_known(true) } else { pd_ts_pd(0) };
            let mut r = pd_routine(id);
            r.call_sites
                .push(pd_call_site(cs, "P", vec![pd_arg_binding(0, Some(arg))]));
            r
        }
        let base = || Rev {
            routines: vec![
                pass("A", "a1", false),
                pass("B", "b1", false),
                pass("C", "c1", false),
                pd_routine("P"),
                pd_routine("Q"),
            ],
            edges: vec![
                ("A", edge("direct-call", Some("a1"), "C")),
                ("C", edge("direct-call", Some("c1"), "P")),
                ("B", edge("direct-call", Some("b1"), "Q")),
            ],
            producers: vec![producer("P"), producer("Q")],
        };
        let r0 = base();
        let (want, got, report, prev) = r0.solve_both(None);
        assert_eq!(got, want, "cold: equals full");
        assert_eq!(report.reused, 0);

        // No edit: everything copied.
        let (want, got, report, _) = base().solve_both(Some(&prev));
        assert_eq!(got, want, "no edit: equals full");
        assert_eq!((report.reused, report.delta_routines), (2, 0));

        // C passes a temporary record: P re-solved, Q copied.
        let mut r1 = base();
        r1.routines[2] = pass("C", "c1", true);
        let (want, got, report, prev1) = r1.solve_both(Some(&prev));
        assert_eq!(got, want, "temp argument: equals full");
        assert_eq!(report.reused, 1, "temp argument: Q copied, P re-solved");
        assert_ne!(
            want,
            base().solve_both(None).0,
            "precondition: the edit moves the arena"
        );
        let _ = prev1;

        // A new caller X of C: only the new graph sees it.
        let mut r2 = base();
        r2.routines.push(pass("X", "x1", false));
        r2.edges.push(("X", edge("direct-call", Some("x1"), "C")));
        let (want, got, report, _) = r2.solve_both(Some(&prev));
        assert_eq!(got, want, "new caller: equals full");
        assert_eq!(report.reused, 1, "new caller: Q copied");

        // C stops calling P: only the old arena sees it.
        let mut r3 = base();
        r3.routines[2] = pd_routine("C");
        r3.edges.retain(|(f, _)| *f != "C");
        let (want, got, report, _) = r3.solve_both(Some(&prev));
        assert_eq!(got, want, "removed edge: equals full");
        assert_eq!(report.reused, 1, "removed edge: Q copied");
    }

    // ----- Plan 2026-11-03 L2: the parallel fresh-producer walk -----

    /// Runs `f` with every solve checked against the serial walk
    /// ([`super::test_serial`]) and returns how many solves were checked
    /// (at least; a concurrent test's solves may count too).
    fn checked_against_serial(f: impl FnOnce()) -> usize {
        use std::sync::atomic::Ordering::SeqCst;
        let _guard = super::test_serial::check_against_serial();
        let before = super::test_serial::CHECKED.load(SeqCst);
        f();
        super::test_serial::CHECKED.load(SeqCst) - before
    }

    /// The cold composition over `ws` (the served fold's cone, the
    /// cross-app one unless `single_app`): its producer count, or `None`
    /// when the workspace does not build.
    fn compose_producers(ws: &std::path::Path, single_app: bool) -> Option<usize> {
        let inputs = crate::program::inputs::WorkspaceInputs::read(ws, &Default::default());
        let target =
            crate::engine::gate::run::AnalysisTarget::build(&inputs, single_app, "digest").ok()?;
        let model = target.resolved();
        let scope = crate::engine::l4::cone_derived::ConeScope {
            derived: true,
            raw: crate::engine::session::WitnessRequest::primary().scope(model),
        };
        let rel = crate::engine::session::relation_of(&target);
        let (caps, _) = crate::engine::session::compose_cone(model, &rel, scope);
        Some(caps.pd.as_ref().map_or(0, |a| a.producers.len()))
    }

    /// L2's contract on every fixture: with the fresh producers solved on
    /// separate workers and concatenated, the finalized arena, the resolved
    /// entries, the report and the fresh set equal (`==`) the serial walk's
    /// (one interleaved queue, the solve before L2), on every
    /// `tests/r0-corpus/` app (single-app) and on the eight dependency
    /// fixtures (cross-app).
    ///
    /// DISCRIMINATION (2026-11-03, break with Edit, run, revert, run):
    /// (a) shifting every producer's local indices by the first fresh state
    /// instead of by where its own states start fails here with "the
    /// parallel solve's arena differs from the serial walk's"; (b) dropping
    /// the concatenation's edge dedup (one new edge-table entry per
    /// producer per edge) fails here at `finalize`'s debug assertion "one
    /// graph edge is in the solve's edge table twice". With that assertion
    /// disabled too, (b) passes every test: `finalize` merges edges of one
    /// identity, so the duplicates cost only time and memory, never the
    /// arena, and the assertion is the guard. Reverted, green. Finalize's
    /// parallel build (the oracle finalizes with [`super::finalize_serial`]):
    /// (c) filing a state under the routine rank of its pre-rank index
    /// (`r_of[old]`) fails here only since the fixtures also run with their
    /// producers permuted (in node order their states arrive already in rank
    /// order and it passed); (d) taking the highest-ranked shortest link as
    /// the first hop passes here (no fixture state has two shortest links)
    /// and fails the hand-stated `solve_keeps_all_links` and
    /// `solve_keeps_a_link_per_trigger_op`. Reverted, green.
    #[test]
    fn parallel_solve_equals_the_serial_walk_on_every_fixture() {
        use crate::engine::l5::test_support as ts;
        let r0 = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let mut dirs: Vec<_> = walkdir::WalkDir::new(&r0)
            .into_iter()
            .map(|e| e.unwrap().into_path())
            .filter(|p| p.join("app.json").is_file())
            .collect();
        dirs.sort();
        assert!(!dirs.is_empty(), "precondition: r0 dirs under {r0:?}");
        type Writer = (&'static str, fn(&std::path::Path));
        let writers: [Writer; 8] = [
            ("step4", ts::write_fixture_step4),
            ("dep_uncertainty", ts::write_fixture_dep_uncertainty),
            (
                "dep_uncertainty_both_halves",
                ts::write_fixture_dep_uncertainty_both_halves,
            ),
            ("dep_ledger", ts::write_fixture_dep_ledger),
            ("symbol_only_dep", ts::write_fixture_symbol_only_dep),
            ("rule_b", ts::write_fixture_rule_b),
            ("rule_b_event", ts::write_fixture_rule_b_event),
            ("dep_ambiguous", ts::write_fixture_dep_ambiguous),
        ];
        let (mut with_producers, mut multi, mut cross) = (0usize, 0usize, 0usize);
        // The producers as the cone lists them (node order) and permuted
        // ([`super::test_shuffle`]): in node order a small fixture's
        // concatenated states are often already in rank order, which would
        // leave `finalize`'s permutation untested.
        use super::test_shuffle::{LOCK, SEED};
        use std::sync::atomic::Ordering::SeqCst;
        let _lock = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let checked = checked_against_serial(|| {
            for seed in [0, 3] {
                SEED.store(seed, SeqCst);
                for dir in &dirs {
                    let n = compose_producers(dir, true).unwrap_or(0);
                    with_producers += usize::from(n > 0);
                    multi += usize::from(n > 1);
                }
                for (_, write) in writers {
                    let tmp = tempfile::tempdir().unwrap();
                    write(tmp.path());
                    let n = compose_producers(tmp.path(), false).unwrap_or(0);
                    with_producers += usize::from(n > 0);
                    cross += usize::from(n > 0);
                }
            }
            SEED.store(0, SeqCst);
        });
        assert!(
            multi >= 4,
            "precondition: fixtures with several producers ({multi})"
        );
        assert!(
            cross >= 1,
            "precondition: a cross-app fixture with producers ({cross})"
        );
        assert!(
            checked >= with_producers,
            "every solve with producers was checked ({checked} of {with_producers})"
        );
    }

    /// ENG-121: one `SolveScratch` serves every producer of its chunk, cleared per producer.
    /// In a one-thread pool a solve of four or more fresh producers has chunks of at least
    /// `MIN_SOLVE_CHUNK` (4), so the hand-stated solves (four producers sharing edges, whose
    /// walks reach the same states) run on one reused scratch, each checked against the
    /// serial walk. (In a wider pool a solve this small gets one producer per chunk.)
    ///
    /// DISCRIMINATION, on the chunked form (2026-11-17), each red here, then green on revert:
    /// not clearing, between producers, (1) the visited set (an index past the producer's
    /// states), (2) the state names (the arena differs from the serial walk's), (3) the edge
    /// index (an index past the producer's edges).
    #[test]
    fn a_reused_solve_scratch_equals_the_serial_walk() {
        // The precondition: the four hand-stated producers fit one chunk in this pool.
        const _: () = assert!(super::MIN_SOLVE_CHUNK >= 4);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let checked = pool.install(|| {
            checked_against_serial(|| {
                reused_producer_states_equal_a_full_solve();
                solve_is_independent_of_input_order();
            })
        });
        assert!(checked >= 13, "every solve was checked ({checked})");
    }

    /// L2 on the seeded solve: the fresh producers of `solve_seeded` (a
    /// re-solved producer beside a copied one, a new caller, a removed edge)
    /// and the hand-stated canonical-order case (four producers sharing
    /// edges, one edge present twice in the graph, cycles) each equal the
    /// serial walk.
    #[test]
    fn seeded_and_hand_stated_solves_equal_the_serial_walk() {
        let checked = checked_against_serial(|| {
            reused_producer_states_equal_a_full_solve();
            solve_is_independent_of_input_order();
        });
        assert!(checked >= 13, "every solve was checked ({checked})");
    }

    /// L2's contract on the cross-app CDO model (skips without `CDO_WS`,
    /// panics under `ENFORCE_CDO_WS=1`): the cold solve (every producer
    /// fresh; a P change solves the same way, its fold has no seed) equals
    /// the serial walk.
    #[test]
    fn parallel_solve_equals_the_serial_walk_on_cdo() {
        let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
            return;
        };
        crate::big_stack::run_with_big_stack(move || {
            let mut producers = 0;
            let checked = checked_against_serial(|| {
                producers = compose_producers(&ws, false).expect("cross-app CDO builds");
            });
            assert!(
                producers > 1000,
                "precondition: CDO's producers ({producers})"
            );
            assert!(checked >= 1, "the CDO solve was checked");
        });
    }
}
