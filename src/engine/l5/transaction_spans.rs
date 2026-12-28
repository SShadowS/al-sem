//! Transaction spans — faithful port of al-sem
//! `src/engine/transaction-spans.ts`.
//!
//! `compute_transaction_spans` produces a `TransactionSpan` per Commit (and per
//! checked Codeunit.Run). A checked run's seed is NOT a commit of the span's
//! writes (ENG-22, measured on BC 28, Linux and Windows): BC commits only the
//! run's own transaction, and a write of the caller's pending at the run makes
//! the run itself raise an error. Its span answers "which writes may be
//! pending at the run" (d50). For each seed it walks callers BACKWARD
//! over the reverse call graph to find every routine that participates in the
//! transaction; the walk stops at `MAX_DEPTH` and past a routine whose call
//! toward the Commit follows a Commit of its own (below). The span aggregates
//! writes/events (union over the span via the capability-query helpers), the
//! writes and events pending at the Commit, and a `coverage_complete` flag.
//!
//! ## Statement order
//!
//! A `Commit()` ends the transaction it closes and the next one starts after
//! it. The order is read off each routine's control-flow tree as
//! [`super::pending_writes`] reads it (a Commit statement on the way to the
//! target ends what ran before; one in a branch or a loop, or after the
//! target, does not; a checked `Codeunit.Run` is its own transaction):
//! - an earlier Commit of the Commit routine on the way to this one: the span
//!   is the Commit routine alone, from that Commit on;
//! - a caller whose call toward the Commit follows a Commit of its own is in
//!   the span (what it does after that Commit is pending), its callers are
//!   not; a caller that commits only after (or beside) its call does not end
//!   the span, so its callers' earlier writes are pending. With the order
//!   unknown, any Commit in the caller ends the span (the rule before order
//!   was read);
//! - `coverage_complete` reads only what may run before each member's call
//!   toward the Commit: a callee called after the Commit is not in the
//!   transaction, so its gaps are not the span's.
//!
//! ## Role threading
//!
//! al-sem reads `roleOf(r)` to restrict seeding + aggregation to PRIMARY
//! routines. The Rust model has no `roleOf`; role is `is_dep =
//! dep_routine_ids.contains(&r.id)` (empty set ⇒ all primary). We thread the role
//! oracle as `&BTreeSet<String>` (see `entry_points` for the same convention).
//!
//! ## Summaries
//!
//! al-sem reads `routine.summary` (each routine carries its own). The Rust model
//! keeps facts/coverage SEPARATE, so the caller passes a
//! `&HashMap<RoutineId, FullRoutineSummary>` (internal id → summary). A routine
//! with NO entry behaves like al-sem's `r.summary === undefined`:
//! `coverage_complete ← false` and it contributes no tables/events. This mirrors
//! `transaction-spans.ts` lines 100-108 / 155-163 exactly.
//!
//! Determinism: `visited` is a `BTreeSet` (so the per-seed walk's collected set
//! is order-independent); `writes`/`publishes` are `BTreeSet`s; every output Vec
//! is sorted. The seed iteration order over routines follows the input slice
//! order (al-sem iterates `model.routines` for the §B pass and a `Map` keyed by
//! insertion order for the explicit-commit pass — both yield spans in a stable
//! order which downstream Task 2b sorts by the span's own key).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::engine::l4::capability_cone::direct_coverage_gap;
use crate::engine::l4::combined_graph::CombinedEdge;
use crate::engine::l4::cone_derived::{ConeDerivedStore, ResBitset};
use crate::engine::l4::param_guard::{
    FrameGuards, PlatformSites, Req, SiteCallees, across_edge, conjoin, frame_guards_over,
};
use crate::engine::l5::capability_query::reachable_coverage;
use crate::engine::l5::full_summary::FullRoutineSummary;
use crate::engine::l5::pending_writes::{
    Before, CallerBuffers, ForwardSites, Handed, Pending, PendingCtx, RunCleanCones, UnknownCode,
    forward_sites, is_checked_run, pending_of, pending_of_written, pending_runs_first,
    pending_sibling, rows_before, sibling_pending, sites_before, sites_before_where, toward_sites,
};
use crate::engine::l5::reverse_call_graph::ReverseCallGraph;
use crate::program::body::features::{PCallSite, PCallee};
use crate::program::model::events::PageRunStep;
use crate::program::model::projection::ArmRows;
use crate::program::model::workspace::ModelRoutine;
use crate::program::str_pool::SharedStr;

const MAX_DEPTH: usize = 50;

/// Distinguishes an explicit `Commit()` span from a checked run's span (the
/// writes that may be pending at the run, which BC refuses with an error at
/// the run: it commits none of them; ENG-22). The variant keeps its al-sem
/// name (`seedKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedKind {
    ExplicitCommit,
    CheckedRunImplicit,
}

/// A transaction span (al-sem `TransactionSpan`). All id lists SORTED.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionSpan {
    pub seed_kind: SeedKind,
    /// ENG-854: what the seed's Commit may do under the `[CommitBehavior]` on its routes
    /// ([`ExplicitScope::seed_commit`]'s bits): read it through [`Self::never_commits`] and
    /// [`Self::commit_doubt`]. Always `N` for a checked run, which no CommitBehavior stops.
    pub seed_commit: u8,
    /// The Commit operation that bounds the span (for checked-run-implicit, the
    /// checked callsite id — al-sem stores the callsite id here too).
    pub commit_operation_id: String,
    /// For checked-run-implicit seeds only: the callsite id of the checked
    /// Codeunit.Run the span ends at. `None` for explicit.
    pub seed_callsite_id: Option<String>,
    /// The routine containing the bounding Commit.
    pub commit_routine_id: String,
    /// All routines reachable backward from `commit_routine_id` up to a routine
    /// whose call follows a Commit of its own (included), or a root. SORTED.
    pub routines_in_span: Vec<String>,
    /// Union of tables written by any routine in the span. SORTED + deduped.
    pub writes_tables: Vec<String>,
    /// Number of distinct PHYSICAL (non-known-temp) tables written by any routine
    /// in the span. ⟨issue 23 rule⟩ GATES read this; `writes_tables` (temp-
    /// inclusive) is the WITNESS set.
    pub writes_physical_tables_count: usize,
    /// Union of events published by any routine in the span. SORTED + deduped.
    /// Shared texts (ENG-114: on CDO 299,958 names over ~8.6 k texts in 64 spans).
    pub publishes_events: Vec<SharedStr>,
    /// Span entry roots — routines in the span with no upstream caller, and the
    /// Commit routine when an earlier Commit of its own starts the span. SORTED.
    pub span_roots: Vec<String>,
    /// True iff what EVERY routine in `routines_in_span` may run before its call
    /// toward the Commit (the Commit routine: before the Commit) is fully known
    /// (`member_coverage_complete`): a defined summary, and a complete cone or,
    /// with the order known, no gap of its own and complete cones for the
    /// routines it may call first.
    pub coverage_complete: bool,
    /// The physical tables written BEFORE the Commit (engine-switch S8 gap 3,
    /// [`super::pending_writes`]): what this transaction leaves half-written.
    /// SORTED. `writes_tables` above is everything the span can reach.
    pub pending_physical_tables: Vec<String>,
    /// ENG-24: the part of `pending_physical_tables` that only another callee
    /// of a dispatch on the way writes (another subscriber of the event,
    /// whose order is not known, or code the record operation runs first):
    /// a reader labels them. SORTED.
    pub pending_order_unknown_tables: Vec<String>,
    /// ENG-24: what else may leave a write pending at the Commit or checked
    /// run, as labels (`pending_writes::PENDING_*`): a `LockTable`, a write
    /// whose table does not resolve. SORTED.
    pub pending_other: Vec<String>,
    /// ENG-762: more physical tables may have been written before the Commit or checked run,
    /// only through a configured dispatch. The lists above hold only those of
    /// `pending_arm_tables`.
    pub pending_by_arm: bool,
    /// ENG-762: how many of those tables no list above holds (d50's text says it).
    pub pending_arm_unlisted: usize,
    /// ENG-762: the part of `pending_physical_tables` no code before the Commit writes, only a
    /// site in a configured dispatch's arm (the dispatcher's own transaction). SORTED.
    /// `transactionContext` leaves them out; d8, d9 and d50 still read them (ENG-778).
    pub pending_arm_tables: Vec<String>,
    /// ENG-1026: a write into a buffer of its routine's callers is pending too, which counts only
    /// if the buffer is a stored record after all. The detectors take the author's word that it is
    /// not, so no list above holds its table; `transactionContext` does not.
    pub pending_in_buffer: bool,
    /// The events published before the Commit. SORTED.
    /// Shared texts, as `publishes_events` (ENG-114: 221,464 names on CDO).
    pub pending_events: Vec<SharedStr>,
    /// Each span member other than the Commit routine -> how many physical
    /// tables it writes before its call toward the Commit (d8's "manager" test).
    pub pending_physical_by_routine: BTreeMap<String, usize>,
}

impl TransactionSpan {
    /// ENG-854: whether the span's Commit is ignored or raises on every route: no transaction
    /// ends at it.
    pub fn never_commits(&self) -> bool {
        self.seed_commit & crate::engine::l5::commit_scope::N == 0
    }

    /// ENG-854: a sentence (with a leading space) for a Commit that may be ignored or raise. It
    /// claims no route: the zones it rests on follow calls al-sem cannot rule out.
    pub fn commit_doubt(&self) -> Option<&'static str> {
        use crate::engine::l5::commit_scope::{E, I};
        match (self.seed_commit & I != 0, self.seed_commit & E != 0) {
            (false, false) => None,
            (true, false) => Some(
                " al-sem cannot rule out that this Commit runs under CommitBehavior::Ignore, \
                 where it commits nothing.",
            ),
            (false, true) => Some(
                " al-sem cannot rule out that this Commit runs under CommitBehavior::Error, \
                 where it raises an error.",
            ),
            (true, true) => Some(
                " al-sem cannot rule out that this Commit runs under CommitBehavior::Ignore or \
                 CommitBehavior::Error, where it commits nothing or raises an error.",
            ),
        }
    }

    /// ENG-24 (orchestrator ruling): the pending physical tables whose order
    /// is known (`pending_physical_tables` minus
    /// `pending_order_unknown_tables`): what the detectors d8 and d9
    /// gate on and list; the order-unknown ones only appear in their text.
    pub fn known_order_pending_tables(&self) -> Vec<String> {
        self.pending_physical_tables
            .iter()
            .filter(|t| !self.pending_order_unknown_tables.contains(*t))
            .cloned()
            .collect()
    }
}

/// `roleOf(r) === "primary"` — true when NOT in the dependency universe.
fn is_primary(routine: &ModelRoutine, dep_routine_ids: &BTreeSet<String>) -> bool {
    !dep_routine_ids.contains(&routine.id)
}

/// Whether `caller`'s call at `site` is reached only after a Commit of its own
/// has ended the transaction `caller` was entered in: then `caller` is in the
/// span (what it does after that Commit is pending) but its callers are not.
///
/// The order is read as [`sites_before`] reads it: a `Commit()` statement on
/// the way to the call ([`Before::committed`]); one in a branch or a loop, or
/// after the call, closes nothing. When the order is unknown (no row, no site,
/// no tree, or a site the tree does not hold) any Commit in `caller` closes the
/// span, the rule the walk had before it read the order.
fn closes_span(caller: &str, site: Option<&str>, inputs: &SpanInputs<'_>) -> bool {
    if !inputs.commits_by_routine.contains_key(caller) {
        return false;
    }
    let (Some(&r), Some(site)) = (inputs.routine_by_id.get(caller), site) else {
        return true;
    };
    // Engine limits B2: the call is in the row (the `#if` arm) that holds it.
    let r = inputs.arms.row_for(caller, site, r);
    let before = sites_before(r, &[site], false);
    before.all || before.committed
}

/// ENG-850: the routines whose `[CommitBehavior]` may make their scope's explicit commits ignored
/// (`ignore`: the [`I`](crate::engine::l5::commit_scope::I) bit of
/// [`commit_scope::declared`](crate::engine::l5::commit_scope::declared), the one reader of the
/// attribute and the object's `InherentCommitBehavior`, a build-dependent attribute and the
/// property read as "may"), and the ones that surely make them raise (`error`: every row exactly
/// [`E`](crate::engine::l5::commit_scope::E)). `closed`: the routines every caller of which the
/// call graph shows (a `local` procedure no unseen caller may call, `closed_world_temp`'s rule,
/// and no call that did not resolve: ENG-854).
///
/// ENG-854, for the explicit seeds: `may_error` (a row may make its scope's commits raise),
/// `abnormal` (every row surely makes them ignored or raise), `commit_rows` (each Commit -> what
/// the row that holds it declares) and `run_sites` (the sites that start an object, where a
/// scope only MAY follow: [`Step::Run`](crate::engine::l5::commit_scope::Step::Run)).
#[derive(Default)]
pub(crate) struct CommitDeclarers {
    ignore: HashSet<String>,
    error: HashSet<String>,
    closed: HashSet<String>,
    may_error: HashSet<String>,
    abnormal: HashSet<String>,
    commit_rows: HashMap<String, u8>,
    run_sites: HashSet<String>,
}

pub(crate) fn commit_declarers_of(
    model: &crate::program::model::workspace::Model,
    dep_routine_ids: &BTreeSet<String>,
    graph: &crate::engine::l4::combined_graph::PrimaryGraph,
) -> CommitDeclarers {
    use crate::engine::l5::commit_scope::{E, I, N, declared, object_runs};
    let routines = &model.workspace.routines;
    let declaring =
        crate::program::model::declaring::DeclaringObjects::new(&model.workspace.objects);
    let mut out = CommitDeclarers::default();
    // An id is a sure Error (or surely abnormal) only when every row of it is (engine limits
    // B2, per-arm rows), and closed only when every row is.
    let mut not_error: HashSet<&str> = HashSet::new();
    let mut normal: HashSet<&str> = HashSet::new();
    let mut commit_rows: HashMap<&str, u8> = HashMap::new();
    for r in routines {
        let states = declared(r, declaring.of(r)).map_or(N, |d| d.states);
        if states & I != 0 {
            out.ignore.insert(r.id.clone());
        }
        if states & E != 0 {
            out.may_error.insert(r.id.clone());
        }
        if states == E {
            out.error.insert(r.id.clone());
        } else {
            not_error.insert(&r.id);
        }
        if states & N == 0 {
            out.abnormal.insert(r.id.clone());
        } else {
            normal.insert(&r.id);
        }
        // The last row that holds the Commit wins, as `seed_of_commit` picks the seed.
        if is_primary(r, dep_routine_ids) {
            for os in r.operation_sites.iter().filter(|os| os.kind == "commit") {
                commit_rows.insert(&os.id, states);
            }
        }
    }
    out.error.retain(|r| !not_error.contains(r.as_str()));
    out.abnormal.retain(|r| !normal.contains(r.as_str()));
    if out.ignore.is_empty() && out.may_error.is_empty() {
        return out; // no declarer: nothing reads the rest
    }
    out.commit_rows = commit_rows
        .into_iter()
        .map(|(op, states)| (op.to_string(), states))
        .collect();
    // Only `local` procedures are asked about: an interface call, the one kind of site that can hold a
    // certain target beside a set the build chooses from (ENG-1243), cannot run one.
    let unresolved = crate::engine::l5::closed_world_temp::UnresolvedCalls::of(
        routines,
        dep_routine_ids,
        graph,
        &model.calls.platform_sites,
    );
    let mut open: HashSet<&str> = HashSet::new();
    for r in routines {
        if r.kind == "procedure"
            && r.widest_access() == Some("local")
            && !model.may_have_unseen_caller(r)
            && !unresolved.may_call(r)
        {
            out.closed.insert(r.id.clone());
        } else {
            open.insert(&r.id);
        }
    }
    out.closed.retain(|r| !open.contains(r.as_str()));
    out.run_sites = object_runs(model, &[]).into_keys().collect();
    out
}

/// ENG-850: whether every route into `r` passes a routine of `s.base` before it can start (at a
/// routine some caller the graph does not show may call, or none calls). With the sure Error
/// declarers as the base, an Ignore `r` declares is never in force, the Error above it holds
/// (the strictest behavior on a route); with the surely abnormal ones (ENG-854), no Commit in
/// `r` ever commits. Unsure answers (a cycle still open, the depth cap, a dependency caller)
/// say no.
fn shadowed(r: &str, s: &Shadow<'_>, memo: &mut HashMap<String, bool>, depth: usize) -> bool {
    if s.base.contains(r) {
        return true;
    }
    if !s.closed.contains(r) || depth >= MAX_DEPTH {
        return false;
    }
    if let Some(&known) = memo.get(r) {
        return known;
    }
    let callers = s.reverse.get(r).map_or(&[][..], Vec::as_slice);
    let hidden = s
        .typed_callers
        .get(r)
        .is_some_and(|ts| ts.iter().any(|t| !callers.iter().any(|c| c.from == *t)));
    memo.insert(r.to_string(), false);
    let all = !callers.is_empty()
        && !hidden
        && callers
            .iter()
            .all(|c| shadowed(&c.from, s, memo, depth + 1));
    memo.insert(r.to_string(), all);
    all
}

/// ENG-850: where an ignored `Commit()` may leave a write open at a CHECKED run (d50's seeds).
/// The scope lasts for everything a method calls (commit_scope's rule; probed on BC 28: it
/// reaches a callee and a commit inside an unchecked `Codeunit.Run`), and under `Error` a commit
/// raises, which ends the route (the strictest behavior on a route holds). So `zone` is every
/// routine reachable from an Ignore declarer, never entering an Error one, over the span walk's
/// edges and the typed cone edges (`typed_callees`: dependency code's own calls, which the
/// reverse graph does not hold). It also crosses a checked run, which the probe did not try: a
/// "may", like commit_scope's reading of object runs.
///
/// Only checked-run seeds walk by it. An explicit seed's span asks what is pending at a Commit
/// that commits: then every frame on its stack runs normally, and so does every Commit the span
/// clears with. The one exception is a frame above an object run, kept because the scope may not
/// follow into the run (ENG-854): its own Commit is still read as one that ends the transaction.
/// (The BC 28 probe saw the scope follow into an unchecked `Codeunit.Run`.)
///
/// `declares`: the Ignore declarers that are not Error declarers too and not [`shadowed`] by
/// them. `shadow`: that answer, for [`IgnoreZone::under_error`] (`None` in a hand-stated test
/// zone: only `errors` then).
struct IgnoreZone<'a> {
    declares: HashSet<&'a str>,
    errors: &'a HashSet<String>,
    zone: HashSet<&'a str>,
    shadow: Option<Shadow<'a>>,
}

/// The inputs of [`shadowed`], with the memo of its one `base`.
struct Shadow<'a> {
    base: &'a HashSet<String>,
    closed: &'a HashSet<String>,
    reverse: &'a ReverseCallGraph,
    typed_callers: &'a HashMap<&'a str, Vec<&'a str>>,
    memo: std::cell::RefCell<HashMap<String, bool>>,
}

impl Shadow<'_> {
    fn covers(&self, r: &str) -> bool {
        shadowed(r, self, &mut self.memo.borrow_mut(), 0)
    }
}

/// Every routine reachable from `start` over the span walk's edges and the typed cone edges,
/// entering none of `stop`.
fn reach<'a>(
    start: impl Iterator<Item = &'a str>,
    stop: &HashSet<String>,
    out_edges: &HashMap<&'a str, Vec<&'a CombinedEdge>>,
    typed_callees: &HashMap<&'a str, Vec<&'a str>>,
) -> HashSet<&'a str> {
    let mut zone: HashSet<&'a str> = HashSet::new();
    let mut stack: Vec<&'a str> = start.collect();
    while let Some(r) = stack.pop() {
        if !zone.insert(r) {
            continue;
        }
        let calls = out_edges.get(r).map_or(&[][..], Vec::as_slice).iter();
        let typed = typed_callees.get(r).map_or(&[][..], Vec::as_slice).iter();
        for to in calls.map(|e| e.to.as_str()).chain(typed.copied()) {
            if !stop.contains(to) && !zone.contains(to) {
                stack.push(to);
            }
        }
    }
    zone
}

/// ENG-854: what `[CommitBehavior]` does to the explicit seeds, whose own Commit it may stop.
/// `shadow` (base: the surely abnormal declarers) answers "every route into this routine is
/// under an Ignore or an Error"; `error_zone`: the routines an Error may cover (it passes
/// through Ignore declarers: an Ignore under an Error still raises).
struct ExplicitScope<'a> {
    d: &'a CommitDeclarers,
    shadow: Shadow<'a>,
    error_zone: HashSet<&'a str>,
}

impl ExplicitScope<'_> {
    /// What Commit `op` of `routine` may do, in `commit_scope`'s bits: commit
    /// ([`N`](crate::engine::l5::commit_scope::N)), be ignored
    /// ([`I`](crate::engine::l5::commit_scope::I)), raise
    /// ([`E`](crate::engine::l5::commit_scope::E)). Without `N` it never commits: the row that
    /// holds it surely declares Ignore or Error (a stricter caller changes only which), or
    /// every route into it is under one. `I` and `E` are a "may": the zones follow calls the
    /// span walk would not.
    fn seed_commit(&self, routine: &str, op: &str, ignore: Option<&IgnoreZone<'_>>) -> u8 {
        use crate::engine::l5::commit_scope::{E, I, N};
        let mut states = self.d.commit_rows.get(op).copied().unwrap_or(N);
        if self.shadow.covers(routine) {
            states &= !N;
        }
        // A sure Error declarer raises under an Ignore too.
        if !self.d.error.contains(routine) && ignore.is_some_and(|z| self.entered(routine, &z.zone))
        {
            states |= I;
        }
        if self.entered(routine, &self.error_zone) {
            states |= E;
        }
        states
    }

    /// Whether a routine of `zone` calls `routine`. Not "`routine` is in `zone`": a zone holds
    /// ids, so another `#if` arm's own declaration would count for this one.
    fn entered(&self, routine: &str, zone: &HashSet<&str>) -> bool {
        let s = &self.shadow;
        let calls = s.reverse.get(routine).map_or(&[][..], Vec::as_slice);
        let typed = s.typed_callers.get(routine).map_or(&[][..], Vec::as_slice);
        calls.iter().any(|e| zone.contains(e.from.as_str()))
            || typed.iter().any(|t| zone.contains(t))
    }

    /// Whether the call at `caller`'s site starts an object, where its scope only MAY follow. An
    /// event dispatch has no site and is a plain step, as in
    /// [`CommitScopes::step`](crate::engine::l5::commit_scope::CommitScopes::step).
    fn crosses(&self, caller: &CombinedEdge) -> bool {
        caller
            .callsite_id
            .as_ref()
            .or(caller.operation_id.as_ref())
            .is_some_and(|s| self.d.run_sites.contains(s))
    }
}

impl<'a> IgnoreZone<'a> {
    /// Whether every route into `r` passes an Error declarer (`r` one included): a Commit read
    /// as ignored below it raises instead.
    fn under_error(&self, r: &str) -> bool {
        self.errors.contains(r) || self.shadow.as_ref().is_some_and(|s| s.covers(r))
    }

    fn build(
        d: &'a CommitDeclarers,
        out_edges: &HashMap<&'a str, Vec<&'a CombinedEdge>>,
        typed_callees: &HashMap<&'a str, Vec<&'a str>>,
        typed_callers: &'a HashMap<&'a str, Vec<&'a str>>,
        reverse: &'a ReverseCallGraph,
    ) -> Option<Self> {
        let shadow = Shadow {
            base: &d.error,
            closed: &d.closed,
            reverse,
            typed_callers,
            memo: Default::default(),
        };
        let declares: HashSet<&'a str> = d
            .ignore
            .iter()
            .filter(|r| !shadow.covers(r))
            .map(String::as_str)
            .collect();
        let zone = reach(declares.iter().copied(), &d.error, out_edges, typed_callees);
        (!zone.is_empty()).then_some(Self {
            declares,
            errors: &d.error,
            zone,
            shadow: Some(shadow),
        })
    }
}

/// ENG-850: whether a member's callers are walked, and how:
/// - `Closed`: not at all (a Commit of its own ended the transaction they opened);
/// - `NeedsIgnore`: its Commit ended the transaction unless an Ignore declared above is in
///   force, so only callers the Ignore may cover ([`IgnoreZone::zone`]) are followed;
/// - `Ignored`: a Commit below was read as ignored under a declarer at or below it, so an
///   Error-declaring caller is not followed (under it that Commit raises instead);
/// - `Free`: every caller.
///
/// Ordered by how many callers each follows: a member reached in two states keeps the wider.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Walk {
    Closed,
    NeedsIgnore,
    Ignored,
    Free,
}

/// How routine `r` (the seed, or a caller reached from `below`'s walk state) passes the walk
/// up, given `closes` (a Commit of its own precedes its call toward the seed: [`closes_span`],
/// or the seed's own order).
fn walk_state(r: &str, closes: bool, below: Walk, ignore: Option<&IgnoreZone<'_>>) -> Walk {
    let Some(z) = ignore else {
        return if closes { Walk::Closed } else { below };
    };
    if z.errors.contains(r) {
        // Its Commit raises: the route ends there (reached `Free` only: the other states do
        // not follow it).
        return if closes { Walk::Closed } else { below };
    }
    if z.declares.contains(r) {
        return if closes || below != Walk::Free {
            Walk::Ignored
        } else {
            Walk::Free
        };
    }
    match (closes, z.zone.contains(r)) {
        (true, false) => Walk::Closed,
        (true, true) => Walk::NeedsIgnore,
        (false, _) => below,
    }
}

/// ENG-850: the members of a checked run's span under which an Ignore is in force on an
/// admitted route (one the walk took: the requirements passed), so their own Commits are read
/// as ignored: a declarer, a member an admitted caller passes it to (never through an Error
/// declarer), and a member with a caller in the zone the reverse graph does not hold (dependency
/// code: a "may", the requirements unread).
///
/// Its Error stops matter on a route walked freely past a Commit the walk's order does not see
/// (inside a bare block: `cb_tests::an_ignore_passes_no_error_on_a_free_route`), and are also
/// pinned on this function with a hand-stated walk (`cb_tests::ignore_in_force_*`).
fn ignore_in_force(
    reached: &HashMap<String, Vec<Req>>,
    admitted: &[(String, String, bool)],
    z: &IgnoreZone<'_>,
    typed_callers: &HashMap<&str, Vec<&str>>,
    reverse: &ReverseCallGraph,
) -> HashSet<String> {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for (child, caller, _) in admitted {
        children
            .entry(caller.as_str())
            .or_default()
            .push(child.as_str());
    }
    let mut stack: Vec<&str> = reached
        .keys()
        .map(String::as_str)
        .filter(|r| {
            z.declares.contains(*r)
                || typed_callers.get(r).is_some_and(|ts| {
                    ts.iter().any(|t| {
                        z.zone.contains(t)
                            && !reverse
                                .get(*r)
                                .is_some_and(|cs| cs.iter().any(|c| c.from == *t))
                    })
                })
        })
        .filter(|r| !z.errors.contains(*r))
        .collect();
    let mut out: HashSet<String> = HashSet::new();
    while let Some(r) = stack.pop() {
        if !out.insert(r.to_string()) {
            continue;
        }
        for &c in children.get(r).map_or(&[][..], Vec::as_slice) {
            if !z.errors.contains(c) && !out.contains(c) {
                stack.push(c);
            }
        }
    }
    out
}

/// Backward BFS over the reverse graph from `seed`, stopping at `MAX_DEPTH`
/// and past a caller whose call is reached only after a Commit of its own
/// ([`closes_span`]: the caller is in the span, its callers are not). With
/// `seed_open` false (a Commit of the seed ends the transaction before the
/// seed's Commit runs), the span is the seed alone. Returns the visited set (a
/// `BTreeSet` for order-independence).
///
/// A caller that reaches `id` only through a CHECKED run (`if Codeunit.Run(...)`)
/// is not in its transaction: the run is its own (engine-switch S8 gap 3).
///
/// ENG-850: with `ignore` (checked-run seeds only), a member whose Commit an Ignore may
/// suppress keeps the walk open ([`walk_state`]); when that Commit ends the transaction unless
/// an Ignore declared above is in force ([`Walk::NeedsIgnore`]), only callers the Ignore may
/// cover ([`IgnoreZone::zone`]) are followed, until one declares it; past a declarer that
/// covers such a Commit ([`Walk::Ignored`]) an Error-declaring caller is not. A member reached
/// in two states is walked in the wider. Also returns the members whose own Commits are read as
/// ignored ([`ignore_in_force`]; empty with no `ignore`).
///
/// ENG-854: with `explicit` (explicit seeds only), a caller whose every route is under an Ignore
/// or an Error is left out: where it calls, the seed's Commit commits nothing. Only while no
/// object run lies between it and the seed (the scope may not follow into one); a member reached
/// both ways is walked as reached over a run, the wider.
fn backward_cone(
    seed: &str,
    seed_reqs: &[Req],
    seed_walk: Walk,
    ignore: Option<&IgnoreZone<'_>>,
    explicit: Option<&ExplicitScope<'_>>,
    inputs: &SpanInputs<'_>,
    scratch: &mut SpanScratch,
) -> (BTreeSet<String>, HashSet<String>) {
    let seed_open = seed_walk != Walk::Closed;
    // ENG-850: every (member, caller, member's state was `NeedsIgnore`) call the walk took.
    let mut admitted: Vec<(String, String, bool)> = Vec::new();
    // routine -> what its parameters must be for the Commit to run when it is
    // entered (engine-switch S8 gap 3, [`crate::engine::l4::param_guard`]). A
    // caller whose literal argument contradicts that cannot reach the Commit
    // through this call, so it is not in the span. A routine reached again with
    // different requirements keeps none (it may reach the Commit either way).
    let mut reached: HashMap<String, Vec<Req>> = HashMap::new();
    reached.insert(seed.to_string(), seed_reqs.to_vec());
    if !seed_open {
        return (reached.into_keys().collect(), HashSet::new());
    }
    // The members whose callers are walked: reached through at least one call
    // that no Commit of their own precedes (ENG-850: and how, [`Walk`]; ENG-854: and whether
    // over an object run).
    let mut open: HashMap<String, (Walk, bool)> = HashMap::new();
    open.insert(seed.to_string(), (seed_walk, false));
    let frames = &mut scratch.frames;
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    queue.push_back((seed.to_string(), 0));
    while let Some((id, depth)) = queue.pop_front() {
        if depth >= MAX_DEPTH {
            if open.contains_key(&id) && inputs.reverse.get(&id).is_some_and(|c| !c.is_empty()) {
                scratch.truncated = true;
            }
            continue;
        }
        // A member whose every call toward the Commit follows a Commit of its
        // own: the transaction its callers opened ended there.
        let Some(&(walk, over_run)) = open.get(&id) else {
            continue;
        };
        let reqs = reached[&id].clone();
        let Some(callers) = inputs.reverse.get(&id) else {
            continue;
        };
        for caller in callers {
            // ENG-850: on a route no Ignore covers, the Commit below ended the transaction.
            if walk == Walk::NeedsIgnore
                && ignore.is_some_and(|z| !z.zone.contains(caller.from.as_str()))
            {
                continue;
            }
            // ENG-850: under an Error declared above, the ignored Commit below raises instead.
            if walk == Walk::Ignored && ignore.is_some_and(|z| z.under_error(&caller.from)) {
                continue;
            }
            let over_run = explicit.is_some_and(|x| over_run || x.crosses(caller));
            if !over_run && explicit.is_some_and(|x| x.shadow.covers(&caller.from)) {
                continue;
            }
            // Engine limits B2: the caller's row that holds the call (its `#if`
            // arm), for the site, its guard frame and its order.
            let caller_site = caller
                .callsite_id
                .as_deref()
                .or(caller.operation_id.as_deref());
            let caller_routine = inputs
                .routine_by_id
                .get(caller.from.as_str())
                .copied()
                .map(|r| {
                    caller_site.map_or(r, |s| inputs.arms.row_for(caller.from.as_str(), s, r))
                });
            // ENG-691: a platform-event subscriber (a builtin's, or a page run's) shares the call
            // site but takes none of its arguments: no call to substitute through (its requirements on
            // its own parameters do not carry; the site's own guards still apply below).
            let cs = caller
                .callsite_id
                .as_deref()
                .filter(|_| caller.kind != "platform-event")
                .and_then(|cs_id| {
                    caller_routine.and_then(|r| r.call_sites.iter().find(|c| c.id == cs_id))
                });
            // A checked run is its own transaction: its caller is not in this one.
            if cs.is_some_and(|cs| {
                is_checked_run(cs, inputs.routine_by_id.get(id.as_str()).copied())
            }) {
                continue;
            }
            let frame = caller_routine.and_then(|r| {
                frames
                    .entry(frame_key(r))
                    .or_insert_with(|| {
                        frame_guards_over(
                            r,
                            |cs_id| site_callees(inputs, &r.id, cs_id),
                            inputs.routine_by_id,
                        )
                    })
                    .as_ref()
            });
            let across = match cs {
                Some(cs) => across_edge(&reqs, cs, frame),
                None => Some(Vec::new()),
            };
            let edge_reqs: &[Req] = match (frame, caller.callsite_id.as_deref()) {
                (Some(f), Some(cs_id)) => f.by_site.get(cs_id).map_or(&[], Vec::as_slice),
                _ => &[],
            };
            let Some(new) = across.and_then(|a| conjoin(&a, edge_reqs)) else {
                continue; // a literal argument makes the Commit unreachable here
            };
            let site = caller
                .callsite_id
                .as_deref()
                .or(caller.operation_id.as_deref());
            if ignore.is_some() {
                admitted.push((id.clone(), caller.from.clone(), walk == Walk::NeedsIgnore));
            }
            let key = (caller.from.clone(), site.map(str::to_string));
            let closed = match scratch.closes.get(&key) {
                Some(c) => *c,
                None => {
                    let c = closes_span(&caller.from, site, inputs);
                    scratch.closes.insert(key, c);
                    c
                }
            };
            // The closes cache holds the order only: the walk state is read from it per walk.
            let newly_open = match walk_state(&caller.from, closed, walk, ignore) {
                Walk::Closed => false,
                w => match open.get_mut(&caller.from) {
                    None => {
                        open.insert(caller.from.clone(), (w, over_run));
                        true
                    }
                    // Reached before in a narrower state: walk its callers again, wider.
                    Some(old) if w > old.0 || (over_run && !old.1) => {
                        *old = (w.max(old.0), over_run || old.1);
                        true
                    }
                    Some(_) => false,
                },
            };
            match reached.get_mut(&caller.from) {
                None => {
                    reached.insert(caller.from.clone(), new);
                    queue.push_back((caller.from.clone(), depth + 1));
                }
                // Reached before only through calls a Commit precedes: walk its
                // callers now.
                Some(old) if old.is_empty() || *old == new => {
                    if newly_open {
                        queue.push_back((caller.from.clone(), depth + 1));
                    }
                }
                Some(old) => {
                    old.clear();
                    queue.push_back((caller.from.clone(), depth + 1));
                }
            }
        }
    }
    let Some(z) = ignore else {
        return (reached.into_keys().collect(), HashSet::new());
    };
    let in_force = ignore_in_force(&reached, &admitted, z, inputs.typed_callers, inputs.reverse);
    // A caller taken from a `NeedsIgnore` member is in the span only when an Ignore is in force
    // at it: else the Commit below cleared what it did. Keep the members the seed reaches over
    // such calls.
    let mut up: HashMap<&str, Vec<(&str, bool)>> = HashMap::new();
    for (child, caller, needs) in &admitted {
        up.entry(child.as_str())
            .or_default()
            .push((caller.as_str(), *needs));
    }
    let mut kept: BTreeSet<String> = BTreeSet::new();
    let mut stack = vec![seed];
    while let Some(r) = stack.pop() {
        if !kept.insert(r.to_string()) {
            continue;
        }
        for &(c, needs) in up.get(r).map_or(&[][..], Vec::as_slice) {
            if (!needs || in_force.contains(c)) && !kept.contains(c) {
                stack.push(c);
            }
        }
    }
    (kept, in_force)
}

/// Aggregate the writes/events/coverage over a visited span. Mirrors al-sem
/// lines 97-109 / 152-164: a routine with no summary → `coverage_complete` false
/// and contributes nothing; otherwise union its written tables / published events
/// and AND-in its `reachable_coverage == "complete"`.
/// ⟨C1 Task 2⟩ The write / event id-sets come from the folded cone rows
/// (`cone_derived`); the `summaries` lookup stays because BOTH remaining
/// behaviours depend on it — the "no summary ⇒ not complete AND contributes
/// nothing" arm, and `reachable_coverage`, which reads `coverage` (untouched by
/// this arc).
///
/// **The union rides INTERNED IDS, and that is the whole point of this function's
/// shape.** It used to call `ConeDerivedStore::writes_tables_of` /
/// `publishes_events_of` per visited routine, each of which resolves that
/// routine's whole folded-cone window into a fresh `Vec<String>` whose every
/// element is then inserted into a `BTreeSet<String>` and dropped. Censused on BC
/// Base App 8020: **261,772,789 `String`s allocated and discarded per run**, 2,023
/// per visited routine — the measured cost of `context.transaction_spans`. Ids go
/// into a caller-owned [`ResBitset`] instead (one word-OR each, no allocation, and
/// dedupe for free because the interner is injective, so id-dedupe IS
/// string-dedupe), and the set is resolved to `String` ONCE per span template.
///
/// The output is unchanged: `resolve_sorted_ids` sorts by the resolved STRING,
/// which is the order the old `BTreeSet<String>` produced. Bitset order is intern
/// order and is NOT lexicographic — dropping that sort would silently reorder
/// every span's `writes_tables`.
fn aggregate_span(
    visited: &BTreeSet<String>,
    summaries: &HashMap<String, FullRoutineSummary>,
    cone_derived: &ConeDerivedStore,
    writes_bs: &mut ResBitset,
    events_bs: &mut ResBitset,
    phys_bs: &mut ResBitset,
    census: &mut TxSpanCensus,
) -> (Vec<String>, usize, Vec<String>) {
    writes_bs.clear();
    events_bs.clear();
    phys_bs.clear();
    // By code only: d8, d9 and d50 do not count an arm's writes (ENG-778).
    let code = cone_derived.code_only();
    for rid in visited {
        let Some(summary) = summaries.get(rid) else {
            continue;
        };
        writes_bs.insert_all(code.writes_table_ids_of(&summary.routine_id));
        for id in code.physical_write_ids_of(&summary.routine_id) {
            phys_bs.insert(id);
        }
        events_bs.insert_all(code.event_ids_of(&summary.routine_id));
    }
    let writes = resolve_sorted_ids(writes_bs, cone_derived, census);
    let events = resolve_sorted_ids(events_bs, cone_derived, census);
    (writes, phys_bs.len(), events)
}

/// Whether what span member `rid` runs before its call toward the Commit (for
/// the Commit routine: before the Commit; `before`, from [`sites_before`]) is
/// fully known. A member with no summary is not. A member whose whole cone is
/// complete is. Otherwise, with the order known: its own body has no gap
/// (`direct_status`, read for the whole body) and every routine it may call
/// before the target has a complete cone. A callee called after the Commit, or
/// in a branch that does not reach it, is not in this transaction, so its gaps
/// are not this span's. A checked `Codeunit.Run` runs in its own transaction
/// and is skipped, as [`super::pending_writes`] skips its writes. An edge with
/// no site (an event dispatch from a publisher) counts. `own_after`: the
/// member's targets (its sites toward the span; for the seed, its Commit) when
/// the span is proven to fire each target once (ENG-830): then a gap of its own
/// on a site that provably runs after them is not the span's either
/// ([`own_part_complete`], ENG-827). `None`: its own body counts whole.
fn member_coverage_complete(
    rid: &str,
    r: Option<&ModelRoutine>,
    before: Option<&Before>,
    own_after: Option<&[&str]>,
    inputs: &SpanInputs<'_>,
) -> bool {
    let Some(summary) = inputs.summaries.get(rid) else {
        return false;
    };
    if reachable_coverage(summary, None) == "complete" {
        return true;
    }
    let (Some(r), Some(before)) = (r, before) else {
        return false;
    };
    if before.all || !own_part_complete(rid, r, summary, own_after, inputs) {
        return false;
    }
    inputs
        .fwd
        .get(rid)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .all(|(site, to)| {
            if let Some(site) = site {
                if !before.sites.contains(*site) {
                    return true;
                }
                if r.call_sites
                    .iter()
                    .find(|c| c.id == *site)
                    .is_some_and(|cs| is_checked_run(cs, inputs.routine_by_id.get(*to).copied()))
                {
                    return true;
                }
            }
            inputs
                .summaries
                .get(*to)
                .is_some_and(|c| reachable_coverage(c, None) == "complete")
        })
}

/// Whether member `rid`'s own part (row `r`) has no gap. The whole body's status
/// (`direct_status`) folds in every per-site gap of the body, so a gap that runs only
/// after the member's targets would make the span unknown (ENG-827). With `own_after`
/// (the span fires each target once, ENG-830), such a gap is left out, but only on
/// POSITIVE evidence that its site runs after every target ([`sites_after_all`]), never
/// from its absence in `before.sites`, and only with the per-site gaps given
/// ([`SpanInputs::site_gaps`]), a coverage record, one row for the id, and a body of
/// its own ([`direct_coverage_gap`]). A gap with no site stays.
fn own_part_complete(
    rid: &str,
    r: &ModelRoutine,
    summary: &FullRoutineSummary,
    own_after: Option<&[&str]>,
    inputs: &SpanInputs<'_>,
) -> bool {
    let Some(coverage) = summary.coverage.as_ref() else {
        return false;
    };
    if coverage.direct_status == "complete" {
        return true;
    }
    let (Some(targets), Some(gaps)) = (own_after, inputs.site_gaps) else {
        return false;
    };
    // A collided id's status is its rows' least complete; one row says nothing of the others.
    if inputs.arms.rows_or(rid, r).len() > 1 || direct_coverage_gap(r).is_some() {
        return false;
    }
    let Some(after) = r
        .statement_tree
        .as_deref()
        .and_then(|t| sites_after_all(t, targets))
    else {
        return false;
    };
    gaps.get(rid)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .all(|site| site.is_some_and(|s| after.contains(s)))
}

use crate::engine::l5::site_order::sites_after_all;
pub(crate) use crate::engine::l5::site_order::{SiteGaps, site_gaps_of};

/// Resolve a `ResId` set into the sorted-unique `Vec<String>` the old
/// `BTreeSet<String>` produced. The set is already unique (a bitset cannot hold a
/// duplicate); the sort is by string because intern order is not lexicographic.
fn resolve_sorted_ids(
    bs: &ResBitset,
    cone_derived: &ConeDerivedStore,
    census: &mut TxSpanCensus,
) -> Vec<String> {
    let mut out: Vec<String> = bs
        .iter_ids()
        .map(|id| cone_derived.resolve_res(id).to_string())
        .collect();
    census.materialized_strings += out.len();
    out.sort();
    out
}

/// span roots = visited routines with no reverse callers. Mirrors al-sem
/// `[...visited].filter((rid) => (reverse.get(rid) ?? []).length === 0)`.
/// When a Commit of the seed precedes the span's Commit (`seed_open` false),
/// the transaction starts in the seed, after that Commit: the seed is the root.
fn span_roots_of(
    visited: &BTreeSet<String>,
    reverse: &ReverseCallGraph,
    seed: &str,
    seed_open: bool,
) -> Vec<String> {
    let mut roots: Vec<String> = visited
        .iter()
        .filter(|rid| {
            (!seed_open && rid.as_str() == seed)
                || reverse.get(*rid).map(|v| v.is_empty()).unwrap_or(true)
        })
        .cloned()
        .collect();
    roots.sort();
    roots
}

/// What is pending at one Commit or checked run: the [`TransactionSpan`] fields of the same
/// names.
struct PendingAt {
    pending_physical_tables: Vec<String>,
    pending_order_unknown_tables: Vec<String>,
    pending_events: Vec<String>,
    pending_other: Vec<String>,
    pending_by_arm: bool,
    pending_arm_unlisted: usize,
    pending_arm_tables: Vec<String>,
    pending_in_buffer: bool,
    coverage_complete: bool,
    /// ENG-830: each span member's pending table count, the wide read's where it reads wide.
    pending_physical_by_routine: BTreeMap<String, usize>,
}

/// Everything about a span that depends only on the seed ROUTINE.
struct SpanTemplate {
    /// Pending writes of every member except the seed routine (whose part
    /// depends on WHICH Commit), and each member's own count.
    pending_others: Pending,
    /// ENG-24: the physical tables another callee of a dispatch may leave
    /// pending (`add_dispatch_siblings`); not in `pending_by_routine`.
    sibling_tables: BTreeSet<String>,
    pending_by_routine: BTreeMap<String, usize>,
    routines_in_span: Vec<String>,
    writes_tables: Vec<String>,
    writes_physical_tables_count: usize,
    publishes_events: Vec<String>,
    span_roots: Vec<String>,
    /// Every member except the seed routine is [`member_coverage_complete`]
    /// (the seed's part depends on WHICH Commit), its own body read whole.
    others_coverage_complete: bool,
    /// The same with each member's own gaps after its targets left out (ENG-827): read only
    /// for a span proven to fire each target once.
    others_coverage_after: bool,
    /// ENG-830: the per-member part of the "every target fires once" proof, and the members
    /// read wide.
    once: once::OnceTemplate,
    /// ENG-850: whether the seed's own Commits end the transaction (false: an Ignore is in
    /// force at it on a route the walk took; checked runs only).
    seed_commits_end: bool,
}

/// `ALSEM_TXSPAN_CENSUS=1` — the population this module actually processes,
/// printed to stderr at the end of [`compute_transaction_spans`]. Diagnostic
/// only: no production path reads it, and with the env var unset it costs a
/// handful of counter increments and allocates nothing. Mirrors the
/// value-tested census-flag convention in [`crate::engine::l4::cone_census`].
///
/// These are the figures that PRICE this module. `template_calls` is how many
/// seed occurrences ask for a span; `templates` is how many of those actually
/// walk (the cache collapses every commit op of one seed routine onto one
/// walk), so `templates` — not the seed count — is the BFS multiplier.
/// `visited_total` is the number of per-routine aggregate steps summed over
/// those walks: the population every per-visited-routine cost is multiplied by.
/// `payload_strings` is how many `String`s the emitted spans retain in their
/// four id lists.
#[derive(Default)]
struct TxSpanCensus {
    template_calls: usize,
    templates: usize,
    visited_total: usize,
    spans_emitted: usize,
    payload_strings: usize,
    /// Strings ALLOCATED and thrown away inside the per-visited-routine union:
    /// `writes_tables_of` / `publishes_events_of` each resolve their whole
    /// interned window into a fresh `Vec<String>` per visited routine, which is
    /// then inserted into a `BTreeSet<String>` and dropped.
    materialized_strings: usize,
    /// ENG-850: Ignore declarers among primary and dependency routines, Error declarers, the
    /// zone's size, and the checked-run spans whose seed's own Commits are read as ignored.
    cb_ignore_primary: usize,
    cb_ignore_dep: usize,
    cb_error: usize,
    cb_zone: usize,
    cb_seed_commits_ignored: usize,
}

impl TxSpanCensus {
    fn enabled() -> bool {
        std::env::var("ALSEM_TXSPAN_CENSUS").as_deref() == Ok("1")
    }

    fn report(&self) {
        eprintln!(
            "[txspan-census] template_calls={} templates={} visited_total={} \
             spans_emitted={} payload_strings={} materialized_strings={} mean_cone={:.1}",
            self.template_calls,
            self.templates,
            self.visited_total,
            self.spans_emitted,
            self.payload_strings,
            self.materialized_strings,
            if self.templates == 0 {
                0.0
            } else {
                self.visited_total as f64 / self.templates as f64
            },
        );
        eprintln!(
            "[txspan-census] cb_ignore_primary={} cb_ignore_dep={} cb_error={} cb_zone={} \
             cb_seed_commits_ignored={}",
            self.cb_ignore_primary,
            self.cb_ignore_dep,
            self.cb_error,
            self.cb_zone,
            self.cb_seed_commits_ignored,
        );
    }
}

/// Compute-or-lookup the per-seed-routine template: `backward_cone` +
/// `aggregate_span` + `span_roots_of` depend only on `(seed,
/// commits_by_routine, reverse, summaries)` — identical for every commit op on
/// the same routine AND for §B seeds of the same routine (see the CRITICAL
/// semantics note at both call sites), so compute it at most once per distinct
/// seed routine id and cache it.
/// The read-only inputs every span template derives from — grouped so
/// `span_template` takes four parameters instead of nine.
struct SpanInputs<'a> {
    commits_by_routine: &'a BTreeMap<String, Vec<String>>,
    reverse: &'a ReverseCallGraph,
    summaries: &'a HashMap<String, FullRoutineSummary>,
    cone_derived: &'a ConeDerivedStore,
    routine_by_id: &'a HashMap<&'a str, &'a ModelRoutine>,
    /// Every row of a collided id (engine limits B2): the row that holds a
    /// site, and the arms a member walk reads.
    arms: &'a ArmRows<'a>,
    fwd: &'a ForwardSites<'a>,
    /// Every caller's out-edges ([`fwd`](Self::fwd) with each edge's kind and
    /// event, ENG-24).
    out_edges: &'a HashMap<&'a str, Vec<&'a CombinedEdge>>,
    /// [`pending_of`]'s lookups (the ones above, and the collided ids).
    pending: &'a PendingCtx<'a>,
    /// ENG-137: the relation's platform-method sites (empty with no unknown-code facts: every
    /// target-less site is then unknown).
    platform: &'a PlatformSites,
    /// ENG-827: each routine's gaps by site; `None` in tests that give none (a member's own
    /// part is then its whole body's status).
    site_gaps: Option<&'a SiteGaps<'a>>,
    /// ENG-830: every caller (callee) of a routine in the typed edges, both halves: the
    /// dependency code's calls and the dispatches the walked graph lacks.
    typed_callers: &'a HashMap<&'a str, Vec<&'a str>>,
    typed_callees: &'a HashMap<&'a str, Vec<&'a str>>,
    /// ENG-830: the record operations whose trigger code nobody read
    /// ([`UnknownFacts::open_ops`](crate::engine::l5::pending_writes::UnknownFacts::open_ops)).
    open_ops: Option<&'a HashSet<String>>,
    /// ENG-850: where an Ignore may suppress a Commit (`None`: no declarer, or not known).
    ignore: Option<&'a IgnoreZone<'a>>,
    /// ENG-854: what may stop an explicit seed's own Commit.
    explicit: &'a ExplicitScope<'a>,
    /// [`crate::program::model::events::extended_pages`].
    extended_pages: &'a HashMap<&'a str, &'a str>,
    /// ENG-830: `once::self_reach` per seed.
    self_reach: &'a std::cell::RefCell<HashMap<String, bool>>,
}

/// ENG-24: an OnAfter table event's subscriber runs after its record
/// operation has written ([`run_phase`]).
const PHASE_AFTER_WRITE: u8 = 2;

/// ENG-24: when the callee of `e` runs among everything one dispatch runs,
/// for an edge all of whose callees run (not a call's alternatives, `None`):
/// 0 an OnBefore table event's subscriber, 1 the table's own trigger, then the
/// record operation's write, then 2 an OnAfter table event's subscriber or an
/// event subscriber. A table event of another name counts as after the write
/// (its write counts).
fn run_phase(e: &CombinedEdge) -> Option<u8> {
    match e.kind.as_str() {
        "implicit-trigger" => Some(1),
        "table-event" => Some(if e.event_id.as_deref().is_some_and(is_before_event) {
            0
        } else {
            PHASE_AFTER_WRITE
        }),
        // ENG-691: a builtin's platform event (a page run's order is `PageRunStep`'s, read in
        // `add_dispatch_siblings`): its subscribers all run inside the call, in no
        // order the engine knows, siblings as an event's are (no write of the call to order
        // against). A test's handlers are no dispatch of one site: `None`.
        "event-dispatch" | "platform-event" => Some(PHASE_AFTER_WRITE),
        _ => None,
    }
}

/// Whether platform table event `event_id` runs before the table's trigger.
pub(crate) fn is_before_event(event_id: &str) -> bool {
    // The first one: a validate event's id ends in its field's name, which may hold any text.
    event_id
        .split_once("/event/")
        .is_some_and(|(_, name)| name.starts_with("onbefore"))
}

fn edge_site(e: &CombinedEdge) -> Option<&str> {
    e.callsite_id.as_deref().or(e.operation_id.as_deref())
}

/// ENG-24: what member `rid` (row `r`) adds to the span through the other
/// callees of a dispatch that reaches a span member (`visited`): every callee
/// of one runs, so one that may run before a span member's may leave a write
/// pending there (another subscriber of the event, whose order is not known;
/// the table's trigger or an OnBefore event's subscriber, which run first).
/// Each such callee whose cone, without its checked runs, may leave a write
/// pending adds a label to `member` and its physical tables to `tables`.
/// With `every_phase` (ENG-830, a span not proven to fire once), a callee that runs AFTER the
/// span member counts too: the dispatch fires again, and what the first firing's later callees
/// did is pending at the second.
/// A dispatch's callees grouped by (site, event): ENG-691's platform events group per event.
type SiblingGroups<'s, 'a> =
    BTreeMap<(Option<&'s str>, Option<&'s str>), Vec<(&'a CombinedEdge, u8)>>;

fn add_dispatch_siblings<'a>(
    rid: &str,
    r: &ModelRoutine,
    visited: &BTreeSet<String>,
    every_phase: bool,
    inputs: &SpanInputs<'a>,
    member: &mut Pending,
    tables: &mut BTreeSet<String>,
) {
    let out = inputs.out_edges.get(rid).map_or(&[][..], Vec::as_slice);
    // ENG-691 (review r2): a builtin's raise is grouped per EVENT: one call may raise one of
    // several events (`FieldRef.SetFilter` on a field of unknown type: `MakeTextFilter` OR
    // `MakeDateFilter`), alternatives of which only one runs, so their subscribers are no
    // siblings. Every other dispatch groups per site, as before.
    // ENG-837: a page run raises ALL its events, and runs its triggers beside them: they group
    // by the site, in the page's own order ([`PageRunStep`]). (Two triggers of one run are no
    // siblings yet: ENG-867.)
    let page_event = |e: &CombinedEdge| {
        e.kind == "platform-event"
            && e.event_id
                .as_deref()
                .is_some_and(|id| crate::program::model::events::page_event_name(id).is_some())
    };
    let page_runs: BTreeSet<Option<&str>> = out
        .iter()
        .filter(|e| page_event(e))
        .map(|e| edge_site(e))
        .collect();
    let run_trigger = |e: &CombinedEdge| run_phase(e).is_none();
    let step = |e: &'a CombinedEdge| -> Option<PageRunStep<'a>> {
        if page_event(e) {
            return e.event_id.as_deref().and_then(PageRunStep::of_event);
        }
        let t = inputs.routine_by_id.get(e.to.as_str())?;
        run_trigger(e)
            .then(|| PageRunStep::of_trigger(&t.object_id, &t.name, inputs.extended_pages))
    };
    let mut groups: SiblingGroups<'_, 'a> = BTreeMap::new();
    for &e in out {
        let phase = run_phase(e).or_else(|| {
            page_runs
                .contains(&edge_site(e))
                .then_some(PHASE_AFTER_WRITE)
        });
        if let Some(ph) = phase {
            let event = (e.kind == "platform-event" && !page_event(e))
                .then_some(e.event_id.as_deref())
                .flatten();
            groups
                .entry((edge_site(e), event))
                .or_default()
                .push((e, ph));
        }
    }
    for group in groups.values() {
        for &(e, ph) in group {
            let latest_member_after = group
                .iter()
                // One subscriber of two of the page's events is its own sibling.
                .filter(|(e2, _)| {
                    e2.to != e.to || (page_event(e) && page_event(e2) && e2.event_id != e.event_id)
                })
                .filter(|(e2, _)| visited.contains(&e2.to))
                .filter(|(e2, _)| !(run_trigger(e) && run_trigger(e2)))
                .filter(|(e2, _)| {
                    every_phase
                        || match (step(e), step(e2)) {
                            (Some(a), Some(b)) => a.may_precede(&b),
                            _ => true,
                        }
                })
                .map(|&(_, ph2)| ph2)
                .max();
            let Some(member_ph) = latest_member_after.filter(|&m| every_phase || ph <= m) else {
                continue;
            };
            let (p, may) = sibling_pending(e.to.as_str(), inputs.pending);
            member.by_arm.extend(p.by_arm);
            member.undecided.extend(p.undecided);
            if !may {
                continue;
            }
            let name = inputs
                .routine_by_id
                .get(e.to.as_str())
                .map_or(e.to.as_str(), |s| s.name.as_str());
            let event = match e
                .event_id
                .as_deref()
                .and_then(|id| id.rsplit_once("/event/"))
            {
                Some((_, n)) if e.kind == "table-event" => n,
                _ => r.name.as_str(),
            };
            member
                .other
                .insert(match (ph < member_ph, e.kind.as_str()) {
                    (false, _) => pending_sibling(name, event),
                    (true, "implicit-trigger") => {
                        pending_runs_first("trigger", name, "the same record operation")
                    }
                    (true, _) => pending_runs_first("subscriber", name, event),
                });
            tables.extend(p.tables);
        }
    }
}

/// Run-lifetime scratch: the two id bitsets the union fills and clears per
/// template (allocated ONCE for the whole run — see `aggregate_span`) plus the
/// census counters.
struct SpanScratch {
    /// Guard frames, computed on first use (`backward_cone`), per ROW
    /// ([`frame_key`]).
    frames: HashMap<(String, usize), Option<FrameGuards>>,
    /// [`closes_span`] per `(caller, site)`, computed on first use.
    closes: HashMap<(String, Option<String>), bool>,
    writes: ResBitset,
    events: ResBitset,
    phys_writes: ResBitset,
    census: TxSpanCensus,
    /// ENG-830 census: the last [`backward_cone`] stopped at `MAX_DEPTH` with callers left.
    truncated: bool,
}

/// The guard-frame cache key of row `r`: its id and its address. A routine
/// declared in two `#if` arms is two rows of one id, each with its own sites
/// and its own frame (#160 step 11b §4.6, every piece of a key from one row;
/// engine limits B2, per-arm ids): a frame is read from the row that holds
/// the site.
fn frame_key(r: &ModelRoutine) -> (String, usize) {
    (r.id.clone(), std::ptr::from_ref(r) as usize)
}

/// A CHECKED `Codeunit.Run` (its return value is used): a span seed (the
/// writes pending at it make the run fail; ENG-22). Codeunit.Run only; `objectRunReturnUsed === true` only (the
/// STRICT affirmative predicate). NOT Page.Run / Report.Run.
fn is_checked_codeunit_run(cs: &PCallSite) -> bool {
    // ENG-22 review: also a codeunit variable's `Ok := C.Run()`, as the
    // resolver decided it (`PCallSite::checked_run`, the trap rule's).
    cs.checked_run
        || (matches!(&cs.callee, PCallee::ObjectRun { object_kind, .. } if object_kind == "Codeunit")
            && cs.object_run_return_used == Some(true))
}

/// What call site `cs_id` of routine `from` reaches, for its guard frame: the forward sites'
/// targets, else a platform method when the relation's builtin sites hold it, else unknown
/// (ENG-137).
fn site_callees<'a>(inputs: &SpanInputs<'a>, from: &str, cs_id: &str) -> SiteCallees<'a> {
    SiteCallees::of(
        inputs
            .out_edges
            .get(from)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            // ENG-691: a platform-event subscriber (a builtin's, or a page run's) shares the
            // call-site id but takes none of its arguments: no callee of the site.
            .filter(|e| e.kind != "platform-event")
            .filter(|e| e.callsite_id.as_deref().or(e.operation_id.as_deref()) == Some(cs_id))
            .map(|e| e.to.as_str())
            .collect(),
        inputs.platform.contains(cs_id),
    )
}

/// What the seed routine's parameters must be for `site` (a Commit, or a
/// checked run) to run.
fn seed_reqs(
    r: &ModelRoutine,
    site: &str,
    inputs: &SpanInputs<'_>,
    scratch: &mut SpanScratch,
) -> Vec<Req> {
    let compute = || {
        frame_guards_over(
            r,
            |cs_id| site_callees(inputs, &r.id, cs_id),
            inputs.routine_by_id,
        )
    };
    let reqs = |frame: &Option<FrameGuards>| {
        frame
            .as_ref()
            .and_then(|f| f.by_site.get(site).cloned())
            .unwrap_or_default()
    };
    // The frame is the seed row's own (the row that has the site, #160 step
    // 11b §4.6), cached per row as `backward_cone` caches it.
    reqs(scratch.frames.entry(frame_key(r)).or_insert_with(compute))
}

/// `checked`: a checked run's span, which reads [`SpanInputs::ignore`] (ENG-850); an explicit
/// one reads [`SpanInputs::explicit`] (ENG-854).
fn span_template<'c>(
    seed: &str,
    seed_reqs: &[Req],
    seed_walk: Walk,
    checked: bool,
    inputs: &SpanInputs<'_>,
    cache: &'c mut HashMap<String, SpanTemplate>,
    scratch: &mut SpanScratch,
) -> &'c SpanTemplate {
    scratch.census.template_calls += 1;
    let ignore = inputs.ignore.filter(|_| checked);
    let explicit = (!checked && !inputs.explicit.shadow.base.is_empty()).then_some(inputs.explicit);
    let seed_open = seed_walk != Walk::Closed;
    // One template per seed routine, the requirements its Commit needs, and
    // whether a Commit of the seed precedes it (then the seed's callers are
    // not in the span), whether an Ignore may suppress Commits on the way, and whether
    // callers whose Commit never commits are left out.
    let key = format!(
        "{seed}|{seed_reqs:?}|{seed_walk:?}|{}|{}",
        ignore.is_some(),
        explicit.is_some()
    );
    if !cache.contains_key(&key) {
        scratch.truncated = false;
        let (visited, in_force) = backward_cone(
            seed, seed_reqs, seed_walk, ignore, explicit, inputs, scratch,
        );
        scratch.census.templates += 1;
        scratch.census.visited_total += visited.len();
        let (writes_tables, writes_physical_tables_count, publishes_events) = aggregate_span(
            &visited,
            inputs.summaries,
            inputs.cone_derived,
            &mut scratch.writes,
            &mut scratch.events,
            &mut scratch.phys_writes,
            &mut scratch.census,
        );
        // ENG-850: a seed whose Commit closes unless an Ignore is in force, with none in force,
        // ended its transaction as a closed seed does.
        let seed_ends = !seed_open || (seed_walk == Walk::NeedsIgnore && !in_force.contains(seed));
        let span_roots = span_roots_of(&visited, inputs.reverse, seed, !seed_ends);
        let mut pending_others = Pending::default();
        let mut sibling_tables: BTreeSet<String> = BTreeSet::new();
        let mut pending_by_routine: BTreeMap<String, usize> = BTreeMap::new();
        let mut others_coverage_complete = true;
        let mut others_coverage_after = true;
        let mut callers_commit = true;
        for rid in visited.iter().filter(|r| r.as_str() != seed) {
            let Some(r) = inputs.routine_by_id.get(rid.as_str()) else {
                let c = member_coverage_complete(rid, None, None, None, inputs);
                others_coverage_complete &= c;
                others_coverage_after &= c;
                callers_commit = false;
                continue;
            };
            let (targets, unsited) = toward_sites(rid, |to| visited.contains(to), inputs.fwd);
            // Engine limits B2: every `#if` arm (row) of the member that calls
            // toward the Commit, each up to its own call.
            let rows = inputs.arms.rows_or(rid, r);
            // ENG-24: a record operation whose OnAfter table event's
            // subscriber is a span member has written by the time it runs.
            let written: BTreeSet<&str> = inputs
                .out_edges
                .get(rid.as_str())
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|e| {
                    e.kind == "table-event"
                        && run_phase(e) == Some(PHASE_AFTER_WRITE)
                        && visited.contains(&e.to)
                })
                .filter_map(|e| edge_site(e))
                .collect();
            let mut member = Pending::default();
            let commits_end = !in_force.contains(rid);
            for (row, own, before) in rows_before(&rows, &targets, unsited, commits_end) {
                callers_commit &= once::commit_before_each(row, &before, inputs);
                others_coverage_complete &=
                    member_coverage_complete(rid, Some(row), Some(&before), None, inputs);
                others_coverage_after &=
                    member_coverage_complete(rid, Some(row), Some(&before), Some(&targets), inputs);
                let p =
                    pending_of_written(row, &before, &own, &written, commits_end, inputs.pending);
                member.tables.extend(p.tables);
                member.events.extend(p.events);
                member.other.extend(p.other);
                member.arm_tables.extend(p.arm_tables);
                member.by_arm.extend(p.by_arm);
                member.undecided.extend(p.undecided);
            }
            add_dispatch_siblings(
                rid,
                r,
                &visited,
                false,
                inputs,
                &mut member,
                &mut sibling_tables,
            );
            pending_by_routine.insert(rid.clone(), member.tables.union(&member.arm_tables).count());
            pending_others.tables.extend(member.tables);
            pending_others.arm_tables.extend(member.arm_tables);
            pending_others.events.extend(member.events);
            pending_others.other.extend(member.other);
            pending_others.by_arm.extend(member.by_arm);
            pending_others.undecided.extend(member.undecided);
        }
        // ENG-1243: a call of which the build chooses the overload may run a member whose callers are
        // in the span; that caller is not in it, and may have written before.
        if visited.iter().any(|rid| {
            (rid != seed || !seed_ends) && inputs.platform.may_run_by_build(rid.as_str())
        }) {
            others_coverage_complete = false;
            others_coverage_after = false;
        }
        let mut once = once::template(seed, &visited, &span_roots, scratch.truncated, inputs);
        once.callers_commit = callers_commit;
        cache.insert(
            key.clone(),
            SpanTemplate {
                pending_others,
                sibling_tables,
                pending_by_routine,
                routines_in_span: visited.iter().cloned().collect(),
                writes_tables,
                writes_physical_tables_count,
                publishes_events,
                span_roots,
                others_coverage_complete,
                others_coverage_after,
                once,
                seed_commits_end: !in_force.contains(seed),
            },
        );
    }
    &cache[&key]
}

/// Compute transaction spans. For each primary-app routine that contains a Commit
/// (and each checked Codeunit.Run), walk callers backward to find
/// every routine that participates in the transaction. Each Commit operation
/// yields one `TransactionSpan`. Mirrors al-sem `computeTransactionSpans`.
///
/// `routines` — the model routines (al-sem `model.routines`).
/// `dep_routine_ids` — the role oracle (empty ⇒ all primary).
/// `reverse` — the reverse call graph (`build_reverse_call_graph`).
/// `summaries` — internal RoutineId → its `FullRoutineSummary`; a routine with no
/// entry behaves like al-sem's `summary === undefined`.
/// `cone_derived` — ⟨C1 Task 2⟩ the folded cone substrate the span's
/// `writes_tables` / `publishes_events` unions read; must be the store built
/// from the SAME cone walk that produced `summaries`.
/// Tests only: no per-site gaps given (a member's own part is its whole body's status).
#[cfg(test)]
pub(crate) fn compute_transaction_spans(
    routines: &[ModelRoutine],
    dep_routine_ids: &BTreeSet<String>,
    reverse: &ReverseCallGraph,
    summaries: &HashMap<String, FullRoutineSummary>,
    cone_derived: &ConeDerivedStore,
    typed: &[crate::engine::l4::combined_graph::TypedEdge],
    unknown_facts: Option<&crate::engine::l5::pending_writes::UnknownFacts>,
) -> Vec<TransactionSpan> {
    compute_transaction_spans_with_gaps(
        routines,
        dep_routine_ids,
        reverse,
        summaries,
        cone_derived,
        typed,
        unknown_facts,
        None,
        &CommitDeclarers::default(),
        &HashMap::new(),
        None,
    )
}

/// [`compute_transaction_spans`] with the per-site gaps ([`SpanInputs::site_gaps`]): in a span
/// proven to fire each target once, a member's own gap after its target is not the span's.
/// `commit_declarers` ([`commit_declarers_of`]) lets a checked run's span read past a Commit an
/// Ignore may suppress (ENG-850), and says what an explicit seed's Commit may do (ENG-854).
/// `buffers`: the writes left out on the author's word (ENG-1026).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_transaction_spans_with_gaps(
    routines: &[ModelRoutine],
    dep_routine_ids: &BTreeSet<String>,
    reverse: &ReverseCallGraph,
    summaries: &HashMap<String, FullRoutineSummary>,
    cone_derived: &ConeDerivedStore,
    typed: &[crate::engine::l4::combined_graph::TypedEdge],
    unknown_facts: Option<&crate::engine::l5::pending_writes::UnknownFacts>,
    site_gaps: Option<&SiteGaps<'_>>,
    commit_declarers: &CommitDeclarers,
    extended_pages: &HashMap<&str, &str>,
    buffers: Option<CallerBuffers<'_>>,
) -> Vec<TransactionSpan> {
    let mut spans: Vec<TransactionSpan> = Vec::new();

    // routineId → its Commit operationIds (operationSites with kind == "commit"),
    // PRIMARY routines only. A BTreeMap so the explicit-commit seed iteration is
    // deterministic (al-sem's Map is insertion-ordered over model.routines; we
    // key-sort, which Task 2b re-sorts by span key anyway).
    // #160 step 11b §4.6: #14, per row, then the projection: a collided id's
    // commits are the union of its primary rows' commits, and each commit seeds
    // from its LAST OWNING row (`seed_of_commit`).
    let rows = crate::program::model::projection::RowsOfId::build(routines);
    let seed_of_commit: HashMap<&str, &ModelRoutine> =
        crate::program::model::projection::last_per_key_pairs(
            routines
                .iter()
                .filter(|r| is_primary(r, dep_routine_ids))
                .flat_map(|r| {
                    r.operation_sites
                        .iter()
                        .filter(|os| os.kind == "commit")
                        .map(move |os| (os.id.as_str(), r))
                }),
        );
    // #16: a collided id's checked-run seeds are the union of its rows' seeds,
    // one span per call-site id, seeded from the LAST row whose site IS a
    // checked run (as `seed_of_commit` picks among the rows that commit).
    let checked_run_seed: HashMap<&str, &ModelRoutine> =
        crate::program::model::projection::last_per_key_pairs(
            routines
                .iter()
                .filter(|r| is_primary(r, dep_routine_ids))
                .flat_map(|r| {
                    r.call_sites
                        .iter()
                        .filter(|cs| is_checked_codeunit_run(cs))
                        .map(move |cs| (cs.id.as_str(), r))
                }),
        );
    let commits_per_row = routines
        .iter()
        .map(|r| {
            if !is_primary(r, dep_routine_ids) {
                return None;
            }
            let commit_ops: Vec<String> = r
                .operation_sites
                .iter()
                .filter(|os| os.kind == "commit")
                .map(|os| os.id.clone())
                .collect();
            (!commit_ops.is_empty()).then_some(commit_ops)
        })
        .collect();
    let commits_by_routine: BTreeMap<String, Vec<String>> =
        crate::program::model::projection::merge_per_id(&rows, commits_per_row, |v| {
            crate::program::model::projection::union_by_value(v, |_| ())
        })
        .into_iter()
        .collect();

    // Everything about a span that depends only on the seed ROUTINE — cached
    // per distinct seed routine id (see `span_template` above `compute_transaction_spans`).
    let mut template_cache: HashMap<String, SpanTemplate> = HashMap::new();
    // The routine row of an id (class P: the LAST row).
    let routine_by_id: HashMap<&str, &ModelRoutine> =
        crate::program::model::projection::last_per_id_borrowed(
            &rows,
            routines.iter().map(Some).collect(),
        );
    let collided: HashSet<&str> = rows.collided().map(|(id, _)| id).collect();
    drop(rows);
    let arms = ArmRows::build(routines);
    let fwd = forward_sites(reverse);
    let clean = RunCleanCones::build(&fwd, &routine_by_id, summaries, &collided, typed);
    // ENG-464: the reach follows dependency code's own calls too, read from the edges the
    // sites were read from.
    let unknown = unknown_facts.map(|f| UnknownCode::build(f, &fwd, routines, &routine_by_id));
    let mut typed_callers: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut typed_callees: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in typed {
        if let Some(to) = e.to.as_deref() {
            typed_callers.entry(to).or_default().push(e.from.as_str());
            typed_callees.entry(e.from.as_str()).or_default().push(to);
        }
    }
    let self_reach_cache = std::cell::RefCell::new(HashMap::new());
    let mut out_edges: HashMap<&str, Vec<&CombinedEdge>> = HashMap::new();
    for e in reverse.values().flatten() {
        out_edges.entry(e.from.as_str()).or_default().push(e);
    }
    let no_platform = PlatformSites::default();
    let d = commit_declarers;
    let ignore_zone = IgnoreZone::build(d, &out_edges, &typed_callees, &typed_callers, reverse);
    let explicit = ExplicitScope {
        d,
        shadow: Shadow {
            base: &d.abnormal,
            closed: &d.closed,
            reverse,
            typed_callers: &typed_callers,
            memo: Default::default(),
        },
        error_zone: reach(
            d.may_error.iter().map(String::as_str),
            &HashSet::new(),
            &out_edges,
            &typed_callees,
        ),
    };
    let handed = |r: &str, i: u32| match buffers {
        Some(b) if b.params.contains(&(r.to_string(), i)) => Handed::Buffer,
        _ => Handed::Physical,
    };
    let pending = PendingCtx {
        fwd: &fwd,
        routines: &routine_by_id,
        summaries,
        cone_derived,
        collided: &collided,
        clean: Some(&clean),
        unknown: unknown.as_ref(),
        passed: Some(&handed),
        buffers,
        wants_keyword: false,
    };
    let inputs = SpanInputs {
        out_edges: &out_edges,
        commits_by_routine: &commits_by_routine,
        reverse,
        summaries,
        cone_derived,
        routine_by_id: &routine_by_id,
        arms: &arms,
        fwd: &fwd,
        pending: &pending,
        platform: unknown_facts.map_or(&no_platform, |f| &*f.platform),
        site_gaps,
        typed_callers: &typed_callers,
        typed_callees: &typed_callees,
        open_ops: unknown_facts.map(|f| &f.open_ops),
        self_reach: &self_reach_cache,
        extended_pages,
        ignore: ignore_zone.as_ref(),
        explicit: &explicit,
    };
    // ENG-830 census lines (`ALSEM_TXSPAN_ONCE`), written at the end.
    let once_lines: std::cell::RefCell<Vec<serde_json::Value>> = Default::default();
    // The seed routine's own pending part, up to ONE Commit (or checked run),
    // joined with the template's, and the span's coverage (`before` read with the template's
    // `seed_commits_end`).
    let pending_at =
        |t: &SpanTemplate, seed: &ModelRoutine, at: &str, before: &Before| -> PendingAt {
            let commits_end = t.seed_commits_end;
            let own =
                pending_of_written(seed, before, &[at], &BTreeSet::new(), commits_end, &pending);
            let order_unknown: Vec<String> = t
                .sibling_tables
                .iter()
                .filter(|s| !t.pending_others.tables.contains(*s) && !own.tables.contains(*s))
                .cloned()
                .collect();
            let other: BTreeSet<String> = t
                .pending_others
                .other
                .iter()
                .cloned()
                .chain(own.other)
                .collect();
            let coverage_complete = t.others_coverage_complete
                && member_coverage_complete(&seed.id, Some(seed), Some(before), None, &inputs);
            let tables: BTreeSet<String> = t
                .pending_others
                .tables
                .iter()
                .cloned()
                .chain(own.tables.iter().cloned())
                .chain(t.sibling_tables.iter().cloned())
                .collect();
            let mut events: BTreeSet<String> = t
                .pending_others
                .events
                .iter()
                .cloned()
                .chain(own.events)
                .collect();
            // ENG-830: reading each member only up to its target holds only when every target
            // fires once per transaction (`once::judge`, which rests on the assumption "an entry
            // point runs once per transaction", `once::TRUST_ENTRY_POINTS_RUN_ONCE`). Otherwise
            // code after a target may run before a later firing of it, so the span reads every
            // member, the seed included, over its whole body. When it holds, a member's own gaps
            // after its targets are not the span's either (ENG-827).
            let narrow = (coverage_complete, tables.len());
            let j = once::judge(&t.once, seed, at, before, &t.routines_in_span, &inputs);
            let (mut tables, mut other) = (tables, other);
            let mut by_routine = t.pending_by_routine.clone();
            let coverage_complete = if j.once() {
                t.others_coverage_after
                    && member_coverage_complete(
                        &seed.id,
                        Some(seed),
                        Some(before),
                        Some(&[at]),
                        &inputs,
                    )
            } else {
                // The whole-body verdict decides (the narrow one may fail only on an order the
                // wide read does not need).
                j.wide_complete
            };
            if !j.once() {
                tables.extend(j.wide.tables.iter().cloned());
                tables.extend(j.wide_siblings.iter().cloned());
                events.extend(j.wide.events.iter().cloned());
                other.extend(j.wide.other.iter().cloned());
                for (rid, &n) in &j.wide_by_routine {
                    let e = by_routine.entry(rid.clone()).or_default();
                    *e = (*e).max(n);
                }
            }
            if once::target().is_some() {
                once_lines.borrow_mut().push(once::line(
                    &t.once,
                    &j,
                    seed,
                    at,
                    t.routines_in_span.len(),
                    narrow,
                    (coverage_complete, tables.len()),
                ));
            }
            // ENG-762: a table written only at a configured dispatch's arm is listed apart (code
            // writing it too makes it code), over the narrow read and, when the span reads wide,
            // the wide one (`j.wide` is empty when every target fires once).
            let by_code = |t2: &String| {
                t.pending_others.tables.contains(t2)
                    || own.tables.contains(t2)
                    || j.wide.tables.contains(t2)
            };
            let arm_tables: BTreeSet<String> = t
                .pending_others
                .arm_tables
                .iter()
                .chain(&own.arm_tables)
                .chain(&j.wide.arm_tables)
                .filter(|t2| !by_code(t2))
                .cloned()
                .collect();
            let through_arm: BTreeSet<&String> = t
                .pending_others
                .by_arm
                .iter()
                .chain(&own.by_arm)
                .chain(&j.wide.by_arm)
                .collect();
            let by_arm = !through_arm.is_empty() || !arm_tables.is_empty();
            // A wide read's dispatch siblings are order-unknown as the narrow ones are, unless a
            // member or the seed writes the table itself (ENG-762: or an arm does).
            let order_unknown: Vec<String> = order_unknown
                .into_iter()
                .chain(j.wide_siblings.iter().cloned())
                .filter(|s| !by_code(s) && !arm_tables.contains(s))
                .collect::<BTreeSet<String>>()
                .into_iter()
                .collect();
            tables.extend(arm_tables.iter().cloned());
            let arm_unlisted = through_arm
                .iter()
                .filter(|t2| !tables.contains(**t2))
                .count();
            PendingAt {
                pending_physical_tables: tables.into_iter().collect(),
                pending_order_unknown_tables: order_unknown,
                pending_events: events.into_iter().collect(),
                pending_other: other.into_iter().collect(),
                pending_by_arm: by_arm,
                pending_arm_unlisted: arm_unlisted,
                pending_arm_tables: arm_tables.into_iter().collect(),
                pending_in_buffer: !t.pending_others.undecided.is_empty()
                    || !own.undecided.is_empty()
                    || !j.wide.undecided.is_empty(),
                coverage_complete,
                pending_physical_by_routine: by_routine,
            }
        };
    // ENG-114: the event names the spans keep, one shared text per name for the whole run
    // (every span lists its whole cone's events, so the same few thousand names repeat).
    let mut event_texts: HashSet<SharedStr> = HashSet::new();
    let mut share = |names: &[String]| -> Vec<SharedStr> {
        names
            .iter()
            .map(|n| {
                if let Some(s) = event_texts.get(n.as_str()) {
                    return s.clone();
                }
                let s = SharedStr::from(n.as_str());
                event_texts.insert(s.clone());
                s
            })
            .collect()
    };
    // ONE bitset pair for the whole run: `aggregate_span` clears and refills them
    // per template, so the union never allocates per routine or per element.
    let mut scratch = SpanScratch {
        frames: HashMap::new(),
        closes: HashMap::new(),
        writes: ResBitset::new(cone_derived.res_universe_len()),
        events: ResBitset::new(cone_derived.res_universe_len()),
        phys_writes: ResBitset::new(cone_derived.res_universe_len()),
        census: TxSpanCensus::default(),
        truncated: false,
    };
    let dep = d
        .ignore
        .iter()
        .filter(|r| dep_routine_ids.contains(*r))
        .count();
    scratch.census.cb_ignore_dep = dep;
    scratch.census.cb_ignore_primary = d.ignore.len() - dep;
    scratch.census.cb_error = d.error.len();
    scratch.census.cb_zone = ignore_zone.as_ref().map_or(0, |z| z.zone.len());

    // --- explicit-commit seeds ---
    for (commit_routine_id, commit_ops) in &commits_by_routine {
        // clone the template fields once per OP (one walk per distinct
        // requirement list — usually one per routine)
        for commit_operation_id in commit_ops {
            let seed = seed_of_commit[commit_operation_id.as_str()];
            let reqs = seed_reqs(seed, commit_operation_id, &inputs, &mut scratch);
            // An earlier Commit of the seed on the way to this one: the span
            // starts after it, in the seed.
            let before = sites_before(seed, &[commit_operation_id.as_str()], false);
            let t = span_template(
                commit_routine_id,
                &reqs,
                walk_state(commit_routine_id, before.committed, Walk::Free, None),
                false,
                &inputs,
                &mut template_cache,
                &mut scratch,
            );
            let PendingAt {
                pending_physical_tables,
                pending_order_unknown_tables,
                pending_events,
                pending_other,
                pending_by_arm,
                pending_arm_unlisted,
                pending_arm_tables,
                pending_in_buffer,
                coverage_complete,
                pending_physical_by_routine,
            } = pending_at(t, seed, commit_operation_id, &before);
            scratch.census.spans_emitted += 1;
            scratch.census.payload_strings += t.routines_in_span.len()
                + t.writes_tables.len()
                + t.publishes_events.len()
                + t.span_roots.len();
            spans.push(TransactionSpan {
                seed_kind: SeedKind::ExplicitCommit,
                seed_commit: explicit.seed_commit(
                    commit_routine_id,
                    commit_operation_id,
                    ignore_zone.as_ref(),
                ),
                commit_operation_id: commit_operation_id.clone(),
                seed_callsite_id: None,
                commit_routine_id: commit_routine_id.clone(),
                routines_in_span: t.routines_in_span.clone(),
                writes_tables: t.writes_tables.clone(),
                writes_physical_tables_count: t.writes_physical_tables_count,
                publishes_events: share(&t.publishes_events),
                span_roots: t.span_roots.clone(),
                coverage_complete,
                pending_physical_tables,
                pending_order_unknown_tables,
                pending_other,
                pending_by_arm,
                pending_arm_unlisted,
                pending_arm_tables,
                pending_in_buffer,
                pending_events: share(&pending_events),
                pending_physical_by_routine,
            });
        }
    }

    // --- §B: synthetic seeds for CHECKED codeunit runs (the writes pending
    // at the run; ENG-22: BC raises an error there, it commits none) ---
    // Codeunit.Run only; objectRunReturnUsed === true only (the STRICT affirmative
    // predicate). NOT Page.Run / Report.Run.
    for r in routines {
        if !is_primary(r, dep_routine_ids) {
            continue;
        }
        for cs in &r.call_sites {
            if !checked_run_seed
                .get(cs.id.as_str())
                .is_some_and(|&seed| std::ptr::eq(seed, r))
            {
                continue;
            }
            let reqs = seed_reqs(r, &cs.id, &inputs, &mut scratch);
            let closes = sites_before(r, &[cs.id.as_str()], false).committed;
            let t = span_template(
                &r.id,
                &reqs,
                walk_state(&r.id, closes, Walk::Free, inputs.ignore),
                true,
                &inputs,
                &mut template_cache,
                &mut scratch,
            );
            // ENG-850: an earlier Commit of the seed an Ignore may suppress leaves the
            // writes before it open at the run (probed on BC 28: the run then raises).
            scratch.census.cb_seed_commits_ignored += usize::from(!t.seed_commits_end);
            let before = sites_before_where(r, &[cs.id.as_str()], false, t.seed_commits_end);
            let PendingAt {
                pending_physical_tables,
                pending_order_unknown_tables,
                pending_events,
                pending_other,
                pending_by_arm,
                pending_arm_unlisted,
                pending_arm_tables,
                pending_in_buffer,
                coverage_complete,
                pending_physical_by_routine,
            } = pending_at(t, r, &cs.id, &before);
            scratch.census.spans_emitted += 1;
            scratch.census.payload_strings += t.routines_in_span.len()
                + t.writes_tables.len()
                + t.publishes_events.len()
                + t.span_roots.len();
            // commitOperationId uses the callsite id (same opaque-string type at
            // runtime); seed_callsite_id provides the typed accessor.
            spans.push(TransactionSpan {
                seed_kind: SeedKind::CheckedRunImplicit,
                seed_commit: crate::engine::l5::commit_scope::N,
                commit_operation_id: cs.id.clone(),
                seed_callsite_id: Some(cs.id.clone()),
                commit_routine_id: r.id.clone(),
                routines_in_span: t.routines_in_span.clone(),
                writes_tables: t.writes_tables.clone(),
                writes_physical_tables_count: t.writes_physical_tables_count,
                publishes_events: share(&t.publishes_events),
                span_roots: t.span_roots.clone(),
                coverage_complete,
                pending_physical_tables,
                pending_order_unknown_tables,
                pending_other,
                pending_by_arm,
                pending_arm_unlisted,
                pending_arm_tables,
                pending_in_buffer,
                pending_events: share(&pending_events),
                pending_physical_by_routine,
            });
        }
    }

    if TxSpanCensus::enabled() {
        scratch.census.report();
    }
    if let Some(path) = once::target() {
        once::write(&path, &once_lines.borrow());
    }
    spans
}

#[path = "transaction_spans_once.rs"]
mod once;

// ===========================================================================
// Native oracles — ground-truth-free invariants on synthetic inputs.
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::reverse_call_graph::build_reverse_call_graph;
    use crate::engine::l5::test_support::{
        cone_store_of, coverage, edge, fact, graph_from_edges, object_run_call_site,
        op_commit_routine, routine, summary,
    };
    use crate::program::body::features::PCFNNode;

    #[test]
    fn explicit_commit_span_is_backward_cone_with_union_and_roots() {
        // Call chain: root → mid → committer.  committer holds Commit (op id "c/op").
        // Backward cone from committer = {committer, mid, root}.
        let routines = vec![
            routine("root", "trigger"),
            routine("mid", "procedure"),
            op_commit_routine("committer", "procedure", &["c/op"]),
        ];
        let graph = graph_from_edges(
            &["root", "mid", "committer"],
            &[edge("root", "mid", "cs1"), edge("mid", "committer", "cs2")],
        );
        let reverse = build_reverse_call_graph(&graph);

        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "committer".to_string(),
            summary(
                "committer",
                vec![fact("insert", "table", Some("t/A"))],
                vec![],
                Some(coverage("complete")),
            ),
        );
        summaries.insert(
            "mid".to_string(),
            summary(
                "mid",
                vec![fact("publish", "event", Some("e/E"))],
                vec![],
                Some(coverage("complete")),
            ),
        );
        summaries.insert(
            "root".to_string(),
            summary("root", vec![], vec![], Some(coverage("complete"))),
        );

        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(spans.len(), 1);
        let span = &spans[0];
        assert_eq!(span.seed_kind, SeedKind::ExplicitCommit);
        assert_eq!(span.commit_operation_id, "c/op");
        assert_eq!(span.commit_routine_id, "committer");
        assert_eq!(span.routines_in_span, vec!["committer", "mid", "root"]);
        assert_eq!(span.writes_tables, vec!["t/A"]);
        assert_eq!(span.publishes_events, vec!["e/E"]);
        // Only `root` has no reverse callers.
        assert_eq!(span.span_roots, vec!["root"]);
        assert!(span.coverage_complete);
    }

    /// ENG-691 (review r1, sol 3): two subscribers of the platform event one builtin call
    /// raises (`go`'s `Round(x)`, one site `cs1`): `a` inserts into X, `b` commits. Their order is
    /// not known, so X may be pending at `b`'s Commit: a sibling of the raise, as a table event's
    /// subscribers are. `go` passes none of its arguments to either.
    ///
    /// Discrimination (2026-12-19): mapping `"platform-event"` to `None` in `run_phase` fails it
    /// (the `pending_physical_tables.contains("t/X")` assert: `pending_physical_tables: []` at
    /// `b`'s Commit); restored, it passes.
    #[test]
    fn a_platform_event_sibling_subscriber_leaves_its_write_pending() {
        let routines = vec![
            routine("go", "procedure"),
            routine("a", "event-subscriber"),
            op_commit_routine("b", "event-subscriber", &["b/op"]),
        ];
        let raise = |to: &str| {
            let mut e = edge("go", to, "go/cs1");
            e.kind = "platform-event".to_string();
            e.operation_id = Some("go/cs1".to_string());
            e
        };
        let graph = graph_from_edges(&["go", "a", "b"], &[raise("a"), raise("b")]);
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "a".to_string(),
            summary(
                "a",
                vec![fact("insert", "table", Some("t/X"))],
                vec![],
                Some(coverage("complete")),
            ),
        );
        for id in ["go", "b"] {
            summaries.insert(
                id.to_string(),
                summary(id, vec![], vec![], Some(coverage("complete"))),
            );
        }
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        let span = spans
            .iter()
            .find(|s| s.commit_routine_id == "b")
            .expect("a span at b's Commit");
        assert!(
            span.routines_in_span.contains(&"go".to_string()),
            "precondition: the raising routine is in the span: {span:?}"
        );
        assert!(
            span.pending_physical_tables.contains(&"t/X".to_string()),
            "{span:?}"
        );
        assert!(
            span.pending_order_unknown_tables
                .contains(&"t/X".to_string()),
            "{span:?}"
        );
    }

    /// ENG-691 (review r2, sol 3): one `FieldRef.SetFilter` on a field of unknown type may raise
    /// `MakeTextFilter` OR `MakeDateFilter`, never both. The Text subscriber `a` inserts into X,
    /// the Date subscriber `b` commits: X cannot be pending at `b`'s Commit from this call (the
    /// two are alternatives, not siblings).
    ///
    /// Discrimination (2026-12-19): grouping `add_dispatch_siblings` by site alone (the event
    /// dropped from the key) fails it (the `!pending_physical_tables.contains("t/X")` assert:
    /// `t/X` pending at `b`'s Commit); restored, it passes.
    #[test]
    fn alternative_platform_events_are_no_siblings() {
        let routines = vec![
            routine("go", "procedure"),
            routine("a", "event-subscriber"),
            op_commit_routine("b", "event-subscriber", &["b/op"]),
        ];
        let raise = |to: &str, event: &str| {
            let mut e = edge("go", to, "go/cs1");
            e.kind = "platform-event".to_string();
            e.operation_id = Some("go/cs1".to_string());
            e.event_id = Some(event.to_string());
            e
        };
        let graph = graph_from_edges(
            &["go", "a", "b"],
            &[
                raise("a", "p/Codeunit/2000000007/event/maketextfilter"),
                raise("b", "p/Codeunit/2000000007/event/makedatefilter"),
            ],
        );
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "a".to_string(),
            summary(
                "a",
                vec![fact("insert", "table", Some("t/X"))],
                vec![],
                Some(coverage("complete")),
            ),
        );
        for id in ["go", "b"] {
            summaries.insert(
                id.to_string(),
                summary(id, vec![], vec![], Some(coverage("complete"))),
            );
        }
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        let span = spans
            .iter()
            .find(|s| s.commit_routine_id == "b")
            .expect("a span at b's Commit");
        assert!(
            span.routines_in_span.contains(&"go".to_string()),
            "precondition: the raising routine is in the span: {span:?}"
        );
        assert!(
            !span.pending_physical_tables.contains(&"t/X".to_string()),
            "{span:?}"
        );
    }

    #[test]
    fn walk_stops_at_another_committing_routine() {
        // outer (commits) → inner (commits). The span seeded at `inner` must NOT
        // include `outer` (the walk stops when it reaches another committer).
        let routines = vec![
            op_commit_routine("outer", "procedure", &["outer/op"]),
            op_commit_routine("inner", "procedure", &["inner/op"]),
        ];
        let graph = graph_from_edges(&["outer", "inner"], &[edge("outer", "inner", "cs1")]);
        let reverse = build_reverse_call_graph(&graph);
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );

        let inner_span = spans
            .iter()
            .find(|s| s.commit_routine_id == "inner")
            .unwrap();
        // backward_cone from inner: visits inner, then its caller outer — but outer
        // is enqueued and on dequeue it's a committer != seed, so it is visited
        // (added) yet its callers are not walked. al-sem adds outer to `visited`.
        // The stop-at-committer rule prevents walking PAST outer, but outer itself
        // is in the cone. Assert that the prior committer bounds the trace: nothing
        // upstream of outer is pulled in.
        assert!(inner_span.routines_in_span.contains(&"inner".to_string()));
        assert!(inner_span.routines_in_span.contains(&"outer".to_string()));

        let outer_span = spans
            .iter()
            .find(|s| s.commit_routine_id == "outer")
            .unwrap();
        // outer's cone: outer only (no callers). inner is DOWNSTREAM (forward), not
        // reached by a backward walk.
        assert_eq!(outer_span.routines_in_span, vec!["outer"]);
    }

    #[test]
    fn walk_does_not_pull_in_callers_past_the_boundary_committer() {
        // grandparent (NO commit) → outer (commits) → inner (commits).
        // Seeded at `inner`, the backward walk reaches `outer`, includes it (the
        // boundary committer is in the cone), but MUST NOT walk past it to
        // `grandparent`. This is the test that actually exercises the
        // `id != seed && commits_by_routine.contains_key(id)` stop guard — the
        // outer→inner-only fixture above cannot, since `outer` has no callers.
        let routines = vec![
            op_commit_routine("grandparent", "procedure", &[]), // no commit ⇒ not a committer
            op_commit_routine("outer", "procedure", &["outer/op"]),
            op_commit_routine("inner", "procedure", &["inner/op"]),
        ];
        let graph = graph_from_edges(
            &["grandparent", "inner", "outer"],
            &[
                edge("grandparent", "outer", "cs1"),
                edge("outer", "inner", "cs2"),
            ],
        );
        let reverse = build_reverse_call_graph(&graph);
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );

        let inner_span = spans
            .iter()
            .find(|s| s.commit_routine_id == "inner")
            .unwrap();
        // Exactly {inner, outer} — `grandparent` (upstream of the boundary
        // committer `outer`) is excluded. Deleting the stop guard would pull
        // `grandparent` in and fail this assertion.
        assert_eq!(inner_span.routines_in_span, vec!["inner", "outer"]);
    }

    #[test]
    fn missing_summary_makes_coverage_incomplete_and_contributes_nothing() {
        let routines = vec![op_commit_routine("c", "procedure", &["c/op"])];
        let graph = graph_from_edges(&["c"], &[]);
        let reverse = build_reverse_call_graph(&graph);
        // No summary entry for "c" → coverage_complete false, no writes/events.
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(spans.len(), 1);
        assert!(!spans[0].coverage_complete);
        assert!(spans[0].writes_tables.is_empty());
        // c has no callers → it is its own span root.
        assert_eq!(spans[0].span_roots, vec!["c"]);
    }

    #[test]
    fn partial_coverage_makes_span_incomplete() {
        let routines = vec![op_commit_routine("c", "procedure", &["c/op"])];
        let graph = graph_from_edges(&["c"], &[]);
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "c".to_string(),
            summary("c", vec![], vec![], Some(coverage("partial"))),
        );
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert!(!spans[0].coverage_complete);
    }

    /// ENG-827, hand-stated: `c` commits (`c/op`) and then calls (`c/cs`), the call carrying a
    /// gap; `c` has no caller, so its one Commit fires once. With the gap's site after the
    /// Commit in the tree the span is complete; each guard turns it back: no coverage record, a
    /// gap with no site, no body of its own (`body_available` false), a second row of the id,
    /// and the gaps not given.
    ///
    /// Discrimination (2026-12-21): deleting each guard in `own_part_complete` (the `None`
    /// coverage return, the `rows_or(..).len() > 1 || direct_coverage_gap` check, `is_some_and`
    /// made `is_none_or`) fails its case; restored, it passes.
    #[test]
    fn a_seeds_gap_after_its_commit_needs_every_guard() {
        let tree: PCFNNode =
            serde_json::from_value(serde_json::json!({"kind": "block", "children": [
                {"kind": "op", "operationId": "c/op"},
                {"kind": "call", "callsiteId": "c/cs"},
            ]}))
            .expect("a tree");
        let row = || {
            let mut r = op_commit_routine("c", "procedure", &["c/op"]);
            r.call_sites
                .push(crate::engine::l5::test_support::call_site(
                    "c/cs",
                    "X",
                    vec![],
                ));
            r.statement_tree = Some(std::sync::Arc::new(tree.clone()));
            r
        };
        let complete = |routines: Vec<ModelRoutine>,
                        cov: Option<crate::engine::l4::capability_cone::CoverageRecord>,
                        site: Option<&str>,
                        given: bool| {
            let graph = graph_from_edges(&["c"], &[]);
            let reverse = build_reverse_call_graph(&graph);
            let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
            summaries.insert("c".to_string(), summary("c", vec![], vec![], cov));
            let gaps: SiteGaps<'_> = [("c", vec![site])].into_iter().collect();
            let spans = compute_transaction_spans_with_gaps(
                &routines,
                &BTreeSet::new(),
                &reverse,
                &summaries,
                &cone_store_of(&summaries),
                &[],
                None,
                given.then_some(&gaps),
                &CommitDeclarers::default(),
                &HashMap::new(),
                None,
            );
            assert_eq!(spans.len(), 1, "one span");
            spans[0].coverage_complete
        };
        let partial = || Some(coverage("partial"));
        let mut bodyless = row();
        bodyless.body_available = false;
        let cases = [
            (
                complete(vec![row()], partial(), Some("c/cs"), true),
                true,
                "the gap is after",
            ),
            (
                complete(vec![row()], None, Some("c/cs"), true),
                false,
                "no coverage record",
            ),
            (
                complete(vec![row()], partial(), None, true),
                false,
                "a gap with no site",
            ),
            (
                complete(vec![bodyless], partial(), Some("c/cs"), true),
                false,
                "no body of its own",
            ),
            (
                complete(vec![row(), row()], partial(), Some("c/cs"), true),
                false,
                "a collided id",
            ),
            (
                complete(vec![row()], partial(), Some("c/cs"), false),
                false,
                "no gaps given",
            ),
        ];
        let wrong: Vec<&str> = cases
            .iter()
            .filter(|(got, want, _)| got != want)
            .map(|c| c.2)
            .collect();
        assert!(wrong.is_empty(), "wrong: {wrong:?}");
    }

    /// Card row 6, hand-stated (no AL source gives it: a member's site id the statement tree
    /// does not hold, such as a `<cs>/callresult` alias): `c` commits (`c/op`) and then runs a
    /// gap (`c/cs`); `m` calls `c` at `m/cs`. With `m/cs` in `m`'s tree, `c`'s one Commit
    /// fires once and its gap after it is not the span's. With a tree that does not hold
    /// `m/cs`, how often `m` calls `c` is not known, so the gap counts.
    ///
    /// Discrimination (2026-12-21): skipping the `target-not-in-tree` clause in
    /// `transaction_spans_once::template` fails it (both trees complete); restored, it passes.
    #[test]
    fn a_target_the_tree_does_not_hold_is_not_trusted_to_fire_once() {
        let held = serde_json::json!({"kind": "block", "children": [
            {"kind": "call", "callsiteId": "m/cs"},
        ]});
        assert!(
            m_calls_c_complete(held, &[], None),
            "precondition: m calls c once, c's gap runs after its Commit"
        );
        let not_held = serde_json::json!({"kind": "block", "children": [
            {"kind": "call", "callsiteId": "m/cs/callresult"},
        ]});
        assert!(
            !m_calls_c_complete(not_held, &[], None),
            "m's tree does not hold its call: c's gap counts"
        );
    }

    /// ENG-830 review r1 (sol P1, Opus P2): `m` (the span's root) is also called by `dep`, a
    /// routine the walked graph does not carry (dependency code calling back: a typed edge
    /// only). `m` is then no entry point, and `dep` may run it again, so `c`'s gap counts.
    ///
    /// Discrimination (2026-12-21): skipping the `caller-outside-graph` clause in
    /// `transaction_spans_once::template` fails it; restored, it passes.
    #[test]
    fn a_caller_the_walk_does_not_follow_is_not_trusted() {
        let typed = [crate::engine::l4::cone_derived::test_facts::call_edge(
            "dep", "m", "dep/cs",
        )];
        assert!(
            !m_calls_c_complete(m_calls_once(), &typed, None),
            "m is called by dependency code too: c's gap counts"
        );
    }

    /// ENG-830 review r1 (sol P1): `m` holds a record operation whose trigger code nobody read
    /// (`UnknownFacts::open_ops`); that code may call `c` again, so `c`'s gap counts.
    ///
    /// Discrimination (2026-12-21): skipping the `unknown-code-trigger` clause in
    /// `transaction_spans_once::unknown_clauses` fails it; restored, it passes.
    #[test]
    fn a_record_operation_with_unread_trigger_code_is_not_trusted() {
        let facts = crate::engine::l5::pending_writes::UnknownFacts {
            open_ops: ["m/rop".to_string()].into_iter().collect(),
            ..Default::default()
        };
        assert!(
            m_calls_c_complete(m_calls_once(), &[], Some(&UnknownFacts::default())),
            "precondition: with no open operation the gap is after the one Commit"
        );
        assert!(
            !m_calls_c_complete(m_calls_once(), &[], Some(&facts)),
            "m's Modify runs trigger code nobody read: c's gap counts"
        );
    }

    /// `m`'s tree: one call toward `c`, then a record operation.
    fn m_calls_once() -> serde_json::Value {
        serde_json::json!({"kind": "block", "children": [
            {"kind": "call", "callsiteId": "m/cs"},
            {"kind": "op", "operationId": "m/rop"},
        ]})
    }

    use crate::engine::l5::pending_writes::UnknownFacts;

    /// `c` commits (`c/op`) and then runs a gap (`c/cs`); `m` calls `c` at `m/cs` (tree
    /// `m_tree`) and modifies a record (`m/rop`). The coverage of `c`'s span.
    fn m_calls_c_complete(
        m_tree: serde_json::Value,
        typed: &[crate::engine::l4::combined_graph::TypedEdge],
        unknown: Option<&UnknownFacts>,
    ) -> bool {
        let mut c = op_commit_routine("c", "procedure", &["c/op"]);
        c.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "c/cs",
                "X",
                vec![],
            ));
        c.statement_tree = Some(std::sync::Arc::new(
            serde_json::from_value(serde_json::json!({"kind": "block", "children": [
                {"kind": "op", "operationId": "c/op"},
                {"kind": "call", "callsiteId": "c/cs"},
            ]}))
            .expect("a tree"),
        ));
        let mut m = routine("m", "procedure");
        m.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "m/cs",
                "C",
                vec![],
            ));
        m.record_operations
            .push(crate::engine::l5::test_support::record_op(
                "m/rop",
                "Modify",
                "R",
                Some("t/R"),
                vec![],
                false,
            ));
        m.statement_tree = Some(std::sync::Arc::new(
            serde_json::from_value(m_tree).expect("a tree"),
        ));
        let graph = graph_from_edges(&["m", "c"], &[edge("m", "c", "m/cs")]);
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "c".to_string(),
            summary("c", vec![], vec![], Some(coverage("partial"))),
        );
        summaries.insert(
            "m".to_string(),
            summary("m", vec![], vec![], Some(coverage("complete"))),
        );
        let gaps: SiteGaps<'_> = [("c", vec![Some("c/cs")])].into_iter().collect();
        let spans = compute_transaction_spans_with_gaps(
            &[m, c],
            &BTreeSet::new(),
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            typed,
            unknown,
            Some(&gaps),
            &CommitDeclarers::default(),
            &HashMap::new(),
            None,
        );
        assert_eq!(spans.len(), 1, "one span");
        assert!(
            spans[0].routines_in_span.contains(&"m".to_string()),
            "precondition"
        );
        spans[0].coverage_complete
    }

    /// The pending tables of the span seeded at `site`.
    fn pending_at_seed(spans: &[TransactionSpan], site: &str) -> Vec<String> {
        spans
            .iter()
            .find(|s| s.seed_callsite_id.as_deref() == Some(site))
            .expect(site)
            .pending_physical_tables
            .clone()
    }

    /// ENG-22 review round 4: a helper's writes behind its own checked run are
    /// not pending after it, but whatever its cone holds that the forward
    /// sites do not explain still is: a write over an edge the primary graph
    /// lacks (`t/X`, stated in the cone only) and one through a callee with no
    /// summary (`t/M`). `root: H(); if Codeunit.Run(..) then;` with
    /// `H: if Codeunit.Run(W) then; M();`.
    #[test]
    fn a_helpers_run_is_left_out_and_its_unexplained_cone_is_kept() {
        let mut root = routine("root", "procedure");
        root.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "root/cs0",
                "H",
                vec![],
            ));
        root.call_sites
            .push(object_run_call_site("root/cs1", "Codeunit", Some(true)));
        let mut h = routine("h", "procedure");
        h.call_sites
            .push(object_run_call_site("h/cs0", "Codeunit", Some(true)));
        h.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "h/cs1",
                "M",
                vec![],
            ));
        let routines = vec![root, h, routine("w", "trigger"), routine("m", "procedure")];
        let graph = graph_from_edges(
            &["root", "h", "w", "m"],
            &[
                edge("root", "h", "root/cs0"),
                edge("h", "w", "h/cs0"),
                edge("h", "m", "h/cs1"),
            ],
        );
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "root".to_string(),
            summary("root", vec![], vec![], Some(coverage("complete"))),
        );
        summaries.insert(
            "h".to_string(),
            summary(
                "h",
                vec![],
                vec![
                    fact("insert", "table", Some("t/W")),
                    fact("insert", "table", Some("t/M")),
                    fact("insert", "table", Some("t/X")),
                ],
                Some(coverage("complete")),
            ),
        );
        summaries.insert(
            "w".to_string(),
            summary(
                "w",
                vec![fact("insert", "table", Some("t/W"))],
                vec![],
                Some(coverage("complete")),
            ),
        );
        let spans = compute_transaction_spans(
            &routines,
            &BTreeSet::new(),
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(pending_at_seed(&spans, "root/cs1"), vec!["t/M", "t/X"]);
    }

    /// ENG-24 (sol round 1): a resolved callee with no row (`ghost`: an edge,
    /// but no model routine) is code not known, as the trap search seeds it:
    /// pending at the checked run after it. Stated by hand: the graph holds
    /// `ghost`, the routines do not.
    /// Break (2026-11-13): drop the absent-row seed in `UnknownCode::build` ->
    /// no label. Fails; restored, it passes.
    #[test]
    fn a_callee_with_no_row_is_unknown_code() {
        let mut root = routine("rootg", "procedure");
        root.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "rootg/cs0",
                "Ghost",
                vec![],
            ));
        root.call_sites
            .push(object_run_call_site("rootg/cs1", "Codeunit", Some(true)));
        let routines = vec![root];
        let graph = graph_from_edges(&["rootg", "ghost"], &[edge("rootg", "ghost", "rootg/cs0")]);
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "rootg".to_string(),
            summary("rootg", vec![], vec![], Some(coverage("complete"))),
        );
        let unknown = crate::engine::l5::pending_writes::UnknownFacts::default();
        let spans = compute_transaction_spans(
            &routines,
            &BTreeSet::new(),
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            Some(&unknown),
        );
        let other = &spans
            .iter()
            .find(|s| s.seed_callsite_id.as_deref() == Some("rootg/cs1"))
            .expect("the checked run's span")
            .pending_other;
        assert!(
            other.iter().any(|o| o == "unknown code behind Ghost"),
            "{other:?}"
        );
    }

    /// ENG-24 (sol round 2): the same callee with no row, reached through a
    /// call the resolver decided is a checked run (`checked_run`, a codeunit
    /// variable's `Ok := C.Run()` whose `OnRun` has no row), leaves nothing
    /// pending: its code ends with the run. Stated by hand.
    /// Break (2026-11-13): drop `cs.checked_run ||` from
    /// `traps::is_checked_run` -> "unknown code behind C.Run". Fails;
    /// restored, it passes.
    #[test]
    fn a_checked_run_to_a_callee_with_no_row_leaves_nothing_pending() {
        let mut root = routine("rootr", "procedure");
        let mut run = crate::engine::l5::test_support::call_site("rootr/cs0", "C.Run", vec![]);
        run.checked_run = true;
        root.call_sites.push(run);
        root.call_sites
            .push(object_run_call_site("rootr/cs1", "Codeunit", Some(true)));
        let routines = vec![root];
        let graph = graph_from_edges(
            &["rootr", "ghostr"],
            &[edge("rootr", "ghostr", "rootr/cs0")],
        );
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        summaries.insert(
            "rootr".to_string(),
            summary("rootr", vec![], vec![], Some(coverage("complete"))),
        );
        let unknown = crate::engine::l5::pending_writes::UnknownFacts::default();
        let spans = compute_transaction_spans(
            &routines,
            &BTreeSet::new(),
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            Some(&unknown),
        );
        let other = &spans
            .iter()
            .find(|s| s.seed_callsite_id.as_deref() == Some("rootr/cs1"))
            .expect("the checked run's span")
            .pending_other;
        assert!(other.is_empty(), "{other:?}");
    }

    /// The platform and other apps run a trigger too, so its callers are never all seen. Stated by
    /// hand: the same `local` routine as a procedure and as a trigger. `UnresolvedCalls` leaves
    /// triggers to this rule (ENG-1026).
    #[test]
    fn a_trigger_is_never_closed() {
        let source = r#"
codeunit 50901 "E1026 C"
{
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Go()
    begin
        Walk();
    end;

    local procedure Walk()
    begin
        Commit();
    end;
}
"#;
        let mut m =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &[("src/C.al".to_string(), source.to_string())],
                "11111111-0000-0000-0000-000000001026",
            );
        let graph = crate::engine::l5::detector_context::build_detector_context(
            &m,
            crate::engine::l5::registry::substrate::ALL,
        )
        .ctx()
        .graph
        .clone();
        let mut closed_as = |kind: &str| {
            let rows = &mut m.workspace.routines;
            let walk = rows
                .iter_mut()
                .find(|r| r.name == "Walk")
                .expect("declared");
            walk.kind = kind.to_string();
            let id = walk.id.clone();
            commit_declarers_of(&m, &BTreeSet::new(), &graph)
                .closed
                .contains(&id)
        };
        assert!(closed_as("procedure"), "the precondition");
        assert!(!closed_as("trigger"));
    }

    /// ENG-22 review round 4: a helper whose cone follows an edge its forward
    /// sites lack (`h3 → u3`, a typed edge only) is not walked: `u3` writes
    /// `t/T`, which the run's target `w3` writes too, so the residue (by table)
    /// could not keep it.
    #[test]
    fn a_helper_with_an_unseen_edge_keeps_its_whole_cone() {
        let mut root = routine("root3", "procedure");
        root.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "root3/cs0",
                "H3",
                vec![],
            ));
        root.call_sites
            .push(object_run_call_site("root3/cs1", "Codeunit", Some(true)));
        let mut h = routine("h3", "procedure");
        h.call_sites
            .push(object_run_call_site("h3/cs0", "Codeunit", Some(true)));
        let routines = vec![
            root,
            h,
            routine("w3", "trigger"),
            routine("u3", "procedure"),
        ];
        let graph = graph_from_edges(
            &["root3", "h3", "w3", "u3"],
            &[edge("root3", "h3", "root3/cs0"), edge("h3", "w3", "h3/cs0")],
        );
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        for (id, direct, inherited) in [
            ("root3", vec![], vec![]),
            ("h3", vec![], vec![fact("insert", "table", Some("t/T"))]),
            ("w3", vec![fact("insert", "table", Some("t/T"))], vec![]),
            ("u3", vec![fact("insert", "table", Some("t/T"))], vec![]),
        ] {
            summaries.insert(
                id.to_string(),
                summary(id, direct, inherited, Some(coverage("complete"))),
            );
        }
        let typed = vec![crate::engine::l4::cone_derived::test_facts::call_edge(
            "h3", "u3", "h3/cs9",
        )];
        let spans = compute_transaction_spans(
            &routines,
            &BTreeSet::new(),
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &typed,
            None,
        );
        assert_eq!(pending_at_seed(&spans, "root3/cs1"), vec!["t/T"]);
    }

    /// ENG-22 review round 4: a collided id's sites are read through one row
    /// only, so its edges are never taken for a checked run: `h2`'s row A calls
    /// `W()` at `h2/cs0`, its last row has a checked run with the same id.
    #[test]
    fn a_collided_helper_keeps_its_whole_cone() {
        let mut root = routine("root2", "procedure");
        root.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "root2/cs0",
                "H2",
                vec![],
            ));
        root.call_sites
            .push(object_run_call_site("root2/cs1", "Codeunit", Some(true)));
        let mut a = routine("h2", "procedure");
        a.call_sites
            .push(crate::engine::l5::test_support::call_site(
                "h2/cs0",
                "W",
                vec![],
            ));
        let mut b = routine("h2", "procedure");
        b.call_sites
            .push(object_run_call_site("h2/cs0", "Codeunit", Some(true)));
        let routines = vec![root, a, b, routine("w2", "procedure")];
        let graph = graph_from_edges(
            &["root2", "h2", "w2"],
            &[edge("root2", "h2", "root2/cs0"), edge("h2", "w2", "h2/cs0")],
        );
        let reverse = build_reverse_call_graph(&graph);
        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        for (id, direct, inherited) in [
            ("root2", vec![], vec![]),
            ("h2", vec![], vec![fact("insert", "table", Some("t/W"))]),
            ("w2", vec![fact("insert", "table", Some("t/W"))], vec![]),
        ] {
            summaries.insert(
                id.to_string(),
                summary(id, direct, inherited, Some(coverage("complete"))),
            );
        }
        let spans = compute_transaction_spans(
            &routines,
            &BTreeSet::new(),
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(pending_at_seed(&spans, "root2/cs1"), vec!["t/W"]);
    }

    #[test]
    fn checked_codeunit_run_yields_implicit_seed() {
        // A routine with a checked Codeunit.Run (objectRunReturnUsed = Some(true)).
        let mut caller = routine("caller", "procedure");
        caller
            .call_sites
            .push(object_run_call_site("caller/cs0", "Codeunit", Some(true)));
        let routines = vec![caller];
        let graph = graph_from_edges(&["caller"], &[]);
        let reverse = build_reverse_call_graph(&graph);
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(spans.len(), 1);
        let span = &spans[0];
        assert_eq!(span.seed_kind, SeedKind::CheckedRunImplicit);
        assert_eq!(span.seed_callsite_id.as_deref(), Some("caller/cs0"));
        assert_eq!(span.commit_operation_id, "caller/cs0");
        assert_eq!(span.commit_routine_id, "caller");
    }

    #[test]
    fn unchecked_run_and_non_codeunit_run_do_not_seed() {
        let mut r = routine("r", "procedure");
        // unchecked Codeunit.Run (return not used) → no seed
        r.call_sites
            .push(object_run_call_site("r/cs0", "Codeunit", Some(false)));
        // checked Page.Run → no seed (only Codeunit has the implicit-commit rule)
        r.call_sites
            .push(object_run_call_site("r/cs1", "Page", Some(true)));
        let routines = vec![r];
        let graph = graph_from_edges(&["r"], &[]);
        let reverse = build_reverse_call_graph(&graph);
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert!(spans.is_empty());
    }

    #[test]
    fn dep_routines_do_not_seed() {
        let routines = vec![op_commit_routine("c", "procedure", &["c/op"])];
        let graph = graph_from_edges(&["c"], &[]);
        let reverse = build_reverse_call_graph(&graph);
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let deps: BTreeSet<String> = ["c".to_string()].into_iter().collect();
        let spans = compute_transaction_spans(
            &routines,
            &deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert!(spans.is_empty());
    }

    #[test]
    fn multi_commit_routine_ops_share_identical_span_shape() {
        // Routine with TWO commit ops: both spans must have identical
        // routines_in_span/writes/events/roots (the template), differing only
        // in commit_operation_id.
        let routines = vec![
            routine("root", "trigger"),
            op_commit_routine("committer", "procedure", &["c/op1", "c/op2"]),
        ];
        let graph = graph_from_edges(&["root", "committer"], &[edge("root", "committer", "cs1")]);
        let reverse = build_reverse_call_graph(&graph);
        let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].routines_in_span, spans[1].routines_in_span);
        assert_eq!(spans[0].span_roots, spans[1].span_roots);
        assert_ne!(spans[0].commit_operation_id, spans[1].commit_operation_id);
    }

    /// The span's write/event unions are deduped ACROSS routines and sorted by the
    /// resolved string, and one routine without a summary still poisons
    /// `coverage_complete`. This is the regression pin for the interned-id union:
    /// the fixture states both preconditions by hand — `t/A` is written by TWO
    /// routines (so a lost dedupe shows), the tables are declared in an order whose
    /// intern order is NOT their string order (so a lost sort shows), and `root`
    /// has no summary entry at all.
    #[test]
    fn span_union_is_deduped_string_sorted_and_coverage_follows_a_missing_summary() {
        let routines = vec![
            routine("root", "trigger"),
            routine("mid", "procedure"),
            op_commit_routine("committer", "procedure", &["c/op"]),
        ];
        let graph = graph_from_edges(
            &["root", "mid", "committer"],
            &[edge("root", "mid", "cs1"), edge("mid", "committer", "cs2")],
        );
        let reverse = build_reverse_call_graph(&graph);

        let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
        // `committer` declares t/Z BEFORE t/A: interning follows declaration order,
        // so id order is (t/Z, t/A) while string order is (t/A, t/Z).
        summaries.insert(
            "committer".to_string(),
            summary(
                "committer",
                vec![
                    fact("insert", "table", Some("t/Z")),
                    fact("insert", "table", Some("t/A")),
                    fact("publish", "event", Some("e/Z")),
                ],
                vec![],
                Some(coverage("complete")),
            ),
        );
        // `mid` writes t/A too — the cross-routine duplicate.
        summaries.insert(
            "mid".to_string(),
            summary(
                "mid",
                vec![
                    fact("insert", "table", Some("t/A")),
                    fact("publish", "event", Some("e/A")),
                ],
                vec![],
                Some(coverage("complete")),
            ),
        );
        // `root` deliberately has NO summary.

        let no_deps = BTreeSet::new();
        let spans = compute_transaction_spans(
            &routines,
            &no_deps,
            &reverse,
            &summaries,
            &cone_store_of(&summaries),
            &[],
            None,
        );
        assert_eq!(spans.len(), 1);
        assert_eq!(
            spans[0].writes_tables,
            vec!["t/A", "t/Z"],
            "union is deduped across routines and sorted by the resolved string"
        );
        assert_eq!(spans[0].publishes_events, vec!["e/A", "e/Z"]);
        assert!(
            !spans[0].coverage_complete,
            "`root` has no summary, so the span is not coverage-complete"
        );
    }
}

// Statement order (a Commit ends its span, the next starts after it), on inline
// AL fixtures through the real pipeline.
#[cfg(test)]
#[path = "transaction_spans_order_tests.rs"]
mod order_tests;

#[cfg(test)]
#[path = "transaction_spans_cb_tests.rs"]
mod cb_tests;
