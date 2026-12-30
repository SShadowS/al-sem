//! The writes PENDING at a Commit (engine-switch S8, triage C gap 3).
//!
//! A transaction span unions each member's whole forward cone, which counts
//! writes that are not in the transaction the Commit ends: the Commit routine's
//! own writes as its caller's, writes after the Commit, writes in a sibling
//! branch that never reaches it, and a checked `Codeunit.Run`'s writes, which
//! run in their own transaction. d8 called a routine a transaction "manager"
//! from that count, and every one of its cross-app findings on CDO/DO was a
//! false positive.
//!
//! Here a span member's pending writes are the effects of the sites that MAY
//! RUN BEFORE its call toward the Commit (for the Commit routine: before the
//! Commit itself), read off the routine's control-flow tree ([`walk_list`]):
//! every earlier statement in the same block, the conditions on the way down,
//! only the branch that holds the target, and the whole body of a loop around
//! it (an earlier iteration). A site's effects are its own physical table
//! writes and published events, plus, for a call, the callee's whole cone. The
//! call toward the Commit itself never counts, even inside a loop: what it
//! reaches is that span member's to count. A checked `Codeunit.Run` in the
//! callee's cone leaves nothing pending (it commits its own writes or rolls
//! them back, ENG-22): a workspace callee that reaches one is walked
//! ([`RunCleanCones`]), and only the writes outside those runs count.
//!
//! A `Commit()` statement on the way to the target (an earlier statement of a
//! block that holds it) ends the earlier transaction: what ran before it is
//! not pending, and the routine's callers are not in the span either
//! ([`Before::committed`], which `transaction_spans` reads as the span's start).
//!
//! A target inside a loop counts the whole body (an earlier iteration), but a
//! `Commit()` that is an earlier statement of a block holding the target in
//! the same iteration ends that too.
//!
//! Known over-approximations (a write that cannot be pending is counted): an
//! earlier statement's branch that always exits, a Commit inside a branch or a
//! loop that does not hold the target (it may not run, so it ends nothing),
//! and a callee that commits (its
//! whole cone counts, also what its own Commit already ended; ENG-427: not for the question
//! `callers-have-pending-writes`, `committing_calls.rs`). Known
//! under-approximation: the other subscribers of an event a span member raises
//! (they run in an unknown order around the one that reaches the Commit) are
//! not counted.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::engine::l4::cone_derived::{ConeDerivedStore, fact_is_known_temp, write_op_bit};
use crate::engine::l4::effect_lattice::TempStateKind;
use crate::engine::l5::closed_world_temp::Buffers;
use crate::engine::l5::full_summary::FullRoutineSummary;
use crate::engine::l5::reverse_call_graph::ReverseCallGraph;
use crate::program::body::control_flow::{Via, reaching_in, reaching_stmts};
use crate::program::body::features::{PCFNNode, PCallSite, PTempState, RECEIVER_PARAM_INDEX};
use crate::program::model::calls::CallTarget;
use crate::program::model::workspace::ModelRoutine;

/// Every caller's out-edges as `(site, callee)`: the site is the edge's call site,
/// or its operation for an implicit trigger; `None` for an edge with neither (an
/// event dispatch from a publisher).
pub(crate) type ForwardSites<'a> = HashMap<&'a str, Vec<(Option<&'a str>, &'a str)>>;

/// ENG-24: the one pending-write rule, kept by the cone fold
/// ([`crate::engine::l4::cone_derived::op_may_leave_write_pending`]).
pub(crate) use crate::engine::l4::cone_derived::op_may_leave_write_pending;

/// ENG-464 (sol r2 item 2): whether `e` is an UNKNOWN alternative of its call site: an edge
/// with no target that is not a platform method (`Resolution::Builtin`): an implementation
/// outside the model (`ExternalTarget`), an unresolved or ambiguous call; or an edge whose
/// dispatch metadata lists implementations that did not resolve.
fn is_unknown_alternative(e: &crate::program::model::calls::CallEdge) -> bool {
    let no_target = match &e.target {
        CallTarget::One(_) => false,
        CallTarget::OneOf { .. } | CallTarget::NotKnown => true,
    };
    (no_target && e.resolution != crate::program::model::taxonomy::Resolution::Builtin)
        || e.dispatch_meta
            .as_ref()
            .is_some_and(|m| !m.unresolved_impls.is_empty())
}

/// ENG-464: whether row `r` (of role `role`) is code nobody read, so a call into it is unknown
/// code: a dependency routine whose code is not loaded
/// ([`crate::program::model::platform_natives::unfetched_dependency`], ENG-466), or a body the
/// parser did not read whole (`parse_incomplete`, sol r2 item 3). The one test d50's reach
/// ([`UnknownFacts::unread`]) and the trap search's seeds both call.
#[must_use]
pub(crate) fn unread_row(r: &ModelRoutine, role: crate::program::model::role::Role) -> bool {
    r.parse_incomplete || crate::program::model::platform_natives::unfetched_dependency(r, role)
}

/// ENG-24: the routines that may reach unknown code, `seeds` and every caller
/// of one except through a checked run (its writes end with the run).
/// `callers(x)` gives `x`'s callers over the edges that are not checked runs.
/// The one closure the trap search's pending writes and this walk use.
pub(crate) fn reach_back<'a, I>(
    seeds: HashSet<&'a str>,
    callers: impl Fn(&'a str) -> I,
) -> HashSet<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut out = seeds.clone();
    let mut q: Vec<&'a str> = seeds.into_iter().collect();
    while let Some(x) = q.pop() {
        for p in callers(x) {
            if out.insert(p) {
                q.push(p);
            }
        }
    }
    out
}

/// ENG-24: the unknown code the walk reads: the call sites ([`unknown_code_sites`])
/// and the routines that may reach one ([`reach_back`]).
pub(crate) struct UnknownCode<'a> {
    pub sites: &'a HashSet<String>,
    pub reach: Reach<'a>,
    /// ENG-382 (sol rebase review P1b): the record operations that run code nobody read
    /// ([`UnknownFacts::open_ops`]), may-clears of their own; `None` where the reader does not
    /// take them ([`UnknownCode::build`], the transaction spans).
    pub open_ops: Option<&'a HashSet<String>>,
    /// ENG-762: [`UnknownFacts::configured`].
    pub configured: &'a crate::program::model::calls::ConfiguredSites,
    /// ENG-1026: the routines that may reach a [`hides_a_write`]; `None` where `open_ops` is.
    pub hidden: Option<&'a HashSet<String>>,
}

impl UnknownCode<'_> {
    /// The call site `id` may run code nobody read, or (ENG-1126, for a reader of `open_ops`) saves
    /// a page's row that may have no change.
    fn is_unknown_site(&self, id: &str) -> bool {
        self.sites.contains(id) || self.open_ops.is_some_and(|ops| ops.contains(id))
    }
}

/// ENG-1026: the rows whose summary leaves out a write on a record that may be temporary, where only
/// the text of a split body ([`ModelRoutine::body_is_split`]) or an interface's parameter list says so.
/// The callers question sees one run of a page's trigger (ENG-1111), so a `no` may not rest on that.
/// ENG-78: so does a row with an `#if` inside a statement, whose other arm may write.
fn hides_a_write(
    model: &crate::program::model::workspace::Model,
    det: &crate::engine::l5::detector_context::DetectorArtifacts,
) -> Vec<u32> {
    let rows = &model.workspace.routines;
    let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
    let may_be_temporary = |s: Option<&PTempState>| {
        use TempStateKind::{Known, ParameterDependent};
        matches!(
            s.map(TempStateKind::from_p_temp_state),
            Some(Known(true) | ParameterDependent(_))
        )
    };
    let mut through_interface: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in det.cone.iter().filter(|e| e.kind == "interface-dispatch") {
        if let (Some(cs), Some(to)) = (e.callsite_id.as_deref(), e.to.as_deref()) {
            through_interface.entry(cs).or_default().push(to);
        }
    }
    let code = det.cone_derived.code_only();
    let hands_over = |cs: &PCallSite| {
        let to = through_interface.get(cs.id.as_str());
        to.into_iter().flatten().any(|to| {
            code.written_parameters(to).iter().any(|&i| {
                may_be_temporary(cs.source_temp_state_for(i))
                    && !by_id.get(to).is_some_and(|t| declares_temporary(t, i))
            })
        })
    };
    let split = |r: &ModelRoutine| {
        let mut ops = r.record_operations.iter();
        let mut handed = r.call_sites.iter().flat_map(|c| &c.argument_bindings);
        r.body_is_split()
            && (ops.any(|o| may_be_temporary(o.temp_state.get(r)))
                || handed.any(|b| may_be_temporary(b.source_temp_state.as_ref()))
                || (r.call_sites.iter()).any(|c| may_be_temporary(c.receiver_temp_state.as_ref())))
    };
    (0u32..)
        .zip(rows)
        .filter(|(_, r)| {
            r.varying_line.is_some() || split(r) || r.call_sites.iter().any(hands_over)
        })
        .map(|(i, _)| i)
        .collect()
}

/// The routines that may reach unknown code: built for one walk ([`UnknownCode::build`]), or
/// the detector run's kept copy ([`UnknownCode::kept`]).
#[derive(Debug)]
pub(crate) enum Reach<'a> {
    Built(HashSet<&'a str>),
    Kept(&'a HashSet<String>),
}

impl Reach<'_> {
    pub(crate) fn contains(&self, id: &str) -> bool {
        match self {
            Reach::Built(s) => s.contains(id),
            Reach::Kept(s) => s.contains(id),
        }
    }

    pub(crate) fn iter(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        match self {
            Reach::Built(s) => Box::new(s.iter().copied()),
            Reach::Kept(s) => Box::new(s.iter().map(String::as_str)),
        }
    }
}

impl<'a> UnknownCode<'a> {
    /// `facts.sites`, and the routines that may reach one of them: over `fwd` (the combined
    /// graph: workspace callers and every event dispatch) and over the dependency half's own
    /// calls (`facts`, rows of `rows`, the model's rows the facts were built over).
    pub(crate) fn build(
        facts: &'a UnknownFacts,
        fwd: &ForwardSites<'a>,
        rows: &'a [ModelRoutine],
        routines: &HashMap<&'a str, &'a ModelRoutine>,
    ) -> Self {
        Self::build_counted(facts, fwd, rows, routines, false).0
    }

    /// [`Self::build`], with the work its `fwd` pass did (call sites indexed plus edges looked
    /// up; sol r3 S3: linear, each caller's sites indexed once, not scanned per edge). With
    /// `open_ops`, a row holding one of [`UnknownFacts::open_ops`] is unknown code too.
    fn build_counted(
        facts: &'a UnknownFacts,
        fwd: &ForwardSites<'a>,
        rows: &'a [ModelRoutine],
        routines: &HashMap<&'a str, &'a ModelRoutine>,
        open_ops: bool,
    ) -> (Self, u64) {
        let mut seeds: HashSet<&'a str> = HashSet::new();
        let mut callers: HashMap<&'a str, Vec<&'a str>> = HashMap::new();
        let mut work = 0u64;
        // Each routine id's call sites by id, over EVERY row of the id (each `#if` alternative
        // owns its sites, ENG-473), built once; first wins (as [`is_run_edge`]'s `find`).
        let mut sites_of: HashMap<&str, HashMap<&str, &crate::program::body::features::PCallSite>> =
            HashMap::new();
        for r in rows {
            work += r.call_sites.len() as u64;
            let index = sites_of.entry(r.id.as_str()).or_default();
            for c in &r.call_sites {
                index.entry(c.id.as_str()).or_insert(c);
            }
        }
        for (&from, outs) in fwd {
            let index = sites_of.get(from);
            for &(site, to) in outs {
                work += 1;
                let run = site
                    .and_then(|s| index.and_then(|i| i.get(s)))
                    .is_some_and(|cs| is_checked_run(cs, routines.get(to).copied()));
                if !run {
                    callers.entry(to).or_default().push(from);
                }
                // A callee with no row: its code is not known, as the trap
                // search seeds it (sol round 1).
                if !routines.contains_key(to) {
                    seeds.insert(to);
                }
            }
        }
        // ENG-464: the dependency half's calls, from the same edges `facts.sites` read (its
        // checked runs already left out, [`UnknownFacts::of`]).
        let row = |i: u32| {
            debug_assert!((i as usize) < rows.len(), "facts over other rows");
            rows.get(i as usize).map(|r| r.id.as_str())
        };
        for &(f, t) in &facts.dependency_calls {
            if let (Some(f), Some(t)) = (row(f), row(t)) {
                callers.entry(t).or_default().push(f);
            }
        }
        for (f, to) in &facts.dependency_rowless {
            if let Some(f) = row(*f) {
                callers.entry(to.as_str()).or_default().push(f);
                seeds.insert(to.as_str());
            }
        }
        // ENG-464 (ENG-466 folded in): a row nobody read is unknown code too.
        seeds.extend(facts.unread.iter().filter_map(|&i| row(i)));
        // ENG-464 (sol review6): a workspace row whose cone lacks a callee's writes.
        seeds.extend(facts.cone_gaps.iter().filter_map(|&i| row(i)));
        // ENG-473 (folded in): an unknown site in ANY row of a routine id seeds it, not only in
        // the last row `routines` keeps (each `#if` alternative owns its sites).
        for r in rows {
            if r.call_sites
                .iter()
                .any(|c| facts.sites.contains(c.id.as_str()))
                || (open_ops
                    && (r.record_operations.iter().map(|o| o.id.as_str()))
                        .chain(r.call_sites.iter().map(|c| c.id.as_str()))
                        .any(|id| facts.open_ops.contains(id)))
            {
                seeds.insert(r.id.as_str());
            }
        }
        let reach = reach_back(seeds, |x| callers.get(x).into_iter().flatten().copied());
        (
            UnknownCode {
                sites: &facts.sites,
                reach: Reach::Built(reach),
                open_ops: open_ops.then_some(&facts.open_ops),
                configured: &facts.configured,
                hidden: None,
            },
            work,
        )
    }

    /// ENG-382: the model's unknown code over the combined graph's reverse edges (the
    /// callers' pending writes read it as the transaction spans do). `facts` are the
    /// relation's ([`crate::engine::l4::exec_relation::ExecRelation::unknown_facts`], ENG-464):
    /// both halves of a cross-app split, so the dependency half's own calls are followed and
    /// its sites are not read as edge-less. The reach is built on first read and kept with the
    /// detector run (`det.unknown_reach`): `facts`, `model` and `det` are one view's, so the
    /// copy lives exactly as long as they do (a refreshed revision builds a new `det`).
    /// It takes [`UnknownFacts::open_ops`] too (sol rebase review P1b): a trigger nobody read
    /// may commit, so its operation is a may-clear and its row unknown code.
    pub(crate) fn kept(
        facts: &'a UnknownFacts,
        model: &'a crate::program::model::workspace::Model,
        det: &'a crate::engine::l5::detector_context::DetectorArtifacts,
    ) -> Self {
        let (reach, hidden) = det.unknown_reach.get_or_init(|| {
            let rows = &model.workspace.routines;
            let routines: HashMap<&str, &ModelRoutine> =
                rows.iter().map(|r| (r.id.as_str(), r)).collect();
            let mut fwd = forward_sites(&det.reverse_call_graph);
            let reach = |facts: &UnknownFacts, fwd: &ForwardSites<'_>| -> HashSet<String> {
                let built = UnknownCode::build_counted(facts, fwd, rows, &routines, true).0;
                built.reach.iter().map(str::to_string).collect()
            };
            let unknown = reach(facts, &fwd);
            // The same walk back from what hides a write. A callee with no row is unknown code only.
            let hiding = UnknownFacts {
                unread: hides_a_write(model, det),
                dependency_calls: facts.dependency_calls.clone(),
                ..Default::default()
            };
            for outs in fwd.values_mut() {
                outs.retain(|(_, to)| routines.contains_key(to));
            }
            (unknown, reach(&hiding, &fwd))
        });
        UnknownCode {
            sites: &facts.sites,
            reach: Reach::Kept(reach),
            open_ops: Some(&facts.open_ops),
            configured: &facts.configured,
            hidden: Some(hidden),
        }
    }
}

/// ENG-382: the sites of `r` that may run unknown code: its own unknown-code calls, and the
/// sites (call sites, record operations) whose callee may reach unknown code, except a checked
/// run. The may-clears of [`sites_before_may`].
pub(crate) fn unknown_at(r: &ModelRoutine, cx: &PendingCtx<'_>) -> BTreeSet<String> {
    let Some(u) = cx.unknown else {
        return BTreeSet::new();
    };
    let mut out: BTreeSet<String> = r
        .call_sites
        .iter()
        .filter(|c| u.is_unknown_site(&c.id))
        .map(|c| c.id.clone())
        .collect();
    // Its own record operations whose trigger code nobody read (sol rebase review P1b), at the
    // statement site the walk meets (ENG-479).
    if let Some(ops) = u.open_ops {
        out.extend(
            r.record_operations
                .iter()
                .filter(|o| ops.contains(o.id.as_str()))
                .map(|o| statement_site(&o.id).to_string()),
        );
    }
    for &(site, to) in cx.fwd.get(r.id.as_str()).map_or(&[][..], Vec::as_slice) {
        let Some(site) = site.filter(|_| u.reach.contains(to)) else {
            continue;
        };
        if r.call_sites
            .iter()
            .find(|c| c.id == site)
            .is_some_and(|cs| is_checked_run(cs, cx.routines.get(to).copied()))
        {
            continue;
        }
        // ENG-479: an operation on a call's result or a FieldRef is no statement site; it
        // runs at its call site, which the walk meets ([`sites_before_may`]).
        let at = statement_site(site);
        out.insert(at.to_string());
    }
    out
}

/// ENG-464: the unknown-code facts of one call split, read from ONE edge set: every caller's
/// calls, the dependency half's included. A cross-app model keeps only the workspace callers'
/// calls (`build_cross_app_base` splits them off before the execution relation is built), so
/// the rule read over `Model::calls` saw every call site in dependency code with no edge.
/// Built once per relation ([`crate::engine::l4::exec_relation::ExecRelation::unknown_facts`]).
#[derive(Debug, Default)]
pub(crate) struct UnknownFacts {
    /// The unknown-code call sites ([`unknown_code_sites`] over both halves).
    pub sites: HashSet<String>,
    /// The dependency half's calls with a target, as (caller row, callee row) indices into
    /// the model's rows: the reach follows exactly the edges that make a site "sited" here.
    /// A checked run is left out (its writes end with the run, [`is_checked_run`]).
    pub dependency_calls: Vec<(u32, u32)>,
    /// Those whose target id has no row (caller row, target id): seeded as unknown code.
    pub dependency_rowless: Vec<(u32, String)>,
    /// The rows nobody read ([`unread_row`]: a symbol-only dependency's routine, ENG-466
    /// folded in, or a body parsed incompletely). Seeded as unknown code: a call into one, from
    /// either half, may run code nobody read.
    pub unread: Vec<u32>,
    /// The workspace rows holding a targeted call the typed cone does not carry
    /// ([`crate::engine::l4::combined_graph::typed_cone_carries`] false: a `Maybe` method edge,
    /// `T.Get(RecordRef)` beside the platform's `Get`). Seeded as unknown code: the pending
    /// effects read a routine's writes from its cone, which lacks that callee's, so a caller of
    /// the row would see none of them (sol review6, a workspace wrapper). The site itself keeps
    /// master's reading. The narrowest answer until ENG-468 carries those writes.
    pub cone_gaps: Vec<u32>,
    /// ENG-382 (sol rebase review P1b): the sites of the open trigger edges (an implicit
    /// trigger that is an unknown alternative: a trigger-firing operation on a table whose
    /// code is not loaded or not known, the adapter's `open_record_edge`), both halves. Keyed
    /// by the operation, so [`unknown_code_sites`] (call sites only) never lists them; an
    /// undecided page save (ENG-1126) is here by its call site and not in `sites`. Read
    /// only by [`UnknownCode::kept`] (the callers' pending writes).
    pub open_ops: HashSet<String>,
    /// ENG-137: every caller's platform-method sites (both halves), the resolution's own set
    /// (`ResolvedCalls::platform_sites`, shared): the guard frames'
    /// [`crate::engine::l4::param_guard::SiteCallees::Platform`] for the cone and the
    /// transaction spans. Set by `ExecRelation::new`; empty from [`Self::of`] alone.
    pub platform: std::sync::Arc<crate::engine::l4::param_guard::PlatformSites>,
    /// ENG-762: the sites in a configured dispatch's arms (`ResolvedCalls::configured`, shared):
    /// what they write is kept apart ([`Pending::arm_tables`]). Set as `platform` is.
    pub configured: std::sync::Arc<crate::program::model::calls::ConfiguredSites>,
}

impl UnknownFacts {
    /// The facts of the split `primary` (workspace callers) + `dependency` over `routines`;
    /// `primary_app` names the primary app's guid for the role rule (`None`: every row primary).
    pub(crate) fn of(
        routines: &[ModelRoutine],
        primary_app: Option<&str>,
        primary: &[crate::program::model::calls::CallEdge],
        dependency: &[crate::program::model::calls::CallEdge],
    ) -> Self {
        Self::of_counted(routines, primary_app, primary, dependency).0
    }

    /// [`Self::of`], with the work its dependency pass did (call sites indexed plus edges
    /// looked up; sol r2 item 5: linear, each caller's sites indexed once).
    fn of_counted(
        routines: &[ModelRoutine],
        primary_app: Option<&str>,
        primary: &[crate::program::model::calls::CallEdge],
        dependency: &[crate::program::model::calls::CallEdge],
    ) -> (Self, u64) {
        let mut sites: HashSet<String> = unknown_code_sites(routines, primary, dependency)
            .into_iter()
            .map(str::to_string)
            .collect();
        // ENG-1126: all code a page's save runs is known, only not whether it runs. `open_ops` has
        // it, for the callers' question; d50 would report a write that may not be there. The trap
        // search keeps it as unknown code: a write may be pending.
        for e in primary.iter().chain(dependency) {
            if e.resolution
                == crate::program::model::taxonomy::Resolution::Unknown(
                    crate::program::model::calls::UnknownReason::PageSaveUndecided,
                )
            {
                sites.remove(&e.callsite_id);
            }
        }
        let unread = (0u32..)
            .zip(routines)
            .filter(|(_, r)| {
                unread_row(
                    r,
                    crate::program::model::role::role_of_app_guid(primary_app, &r.app_guid),
                )
            })
            .map(|(i, _)| i)
            .collect();
        let mut cone_gaps: Vec<u32> = primary
            .iter()
            .filter(|e| match &e.target {
                CallTarget::One(_) => !crate::engine::l4::combined_graph::typed_cone_carries(e),
                // Its call site is unknown code (`is_unknown_alternative`).
                CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
            })
            // Only rows of `routines` (a hand-built model can carry an edge of no row).
            .filter(|e| e.from_ix.get() < routines.len())
            .filter_map(|e| u32::try_from(e.from_ix.get()).ok())
            .collect();
        cone_gaps.sort_unstable();
        cone_gaps.dedup();
        let open_ops = primary
            .iter()
            .chain(dependency)
            .filter(|e| {
                e.dispatch_kind == crate::program::model::taxonomy::DispatchKind::ImplicitTrigger
                    && is_unknown_alternative(e)
            })
            .map(|e| e.callsite_id.clone())
            .collect();
        let mut out = UnknownFacts {
            sites,
            unread,
            cone_gaps,
            open_ops,
            ..Default::default()
        };
        let mut work = 0u64;
        if dependency.is_empty() {
            return (out, work);
        }
        let mut row_of: HashMap<&str, u32> = HashMap::with_capacity(routines.len());
        for (i, r) in routines.iter().enumerate() {
            let i = u32::try_from(i).expect("a row index fits u32");
            row_of.entry(r.id.as_str()).or_insert(i);
        }
        // Each caller's call sites by id, built once per caller (first site wins, as `find`).
        let mut sites_of: HashMap<
            usize,
            HashMap<&str, &crate::program::body::features::PCallSite>,
        > = HashMap::new();
        for e in dependency {
            let to = match &e.target {
                CallTarget::One(to) => to.as_str(),
                // Its call site is unknown code (`is_unknown_alternative`).
                CallTarget::OneOf { .. } | CallTarget::NotKnown => continue,
            };
            let from = e.from_ix.get();
            debug_assert!(from < routines.len(), "an edge of other rows");
            let Some(caller) = routines.get(from) else {
                continue;
            };
            let index = sites_of.entry(from).or_insert_with(|| {
                work += caller.call_sites.len() as u64;
                let mut m = HashMap::with_capacity(caller.call_sites.len());
                for c in &caller.call_sites {
                    m.entry(c.id.as_str()).or_insert(c);
                }
                m
            });
            work += 1;
            let callee = row_of.get(to).map(|&t| &routines[t as usize]);
            if index
                .get(e.callsite_id.as_str())
                .is_some_and(|cs| is_checked_run(cs, callee))
            {
                continue;
            }
            let from = u32::try_from(from).expect("a row index fits u32");
            match row_of.get(to) {
                Some(&t) => out.dependency_calls.push((from, t)),
                None => out.dependency_rowless.push((from, to.to_string())),
            }
        }
        (out, work)
    }
}

/// ENG-24 / ENG-464: the unknown-code classification, the ONE decider of "may this call site
/// run code nobody read", read by d50's reach ([`UnknownFacts::of`]) and by the trap search
/// (the tree's [`crate::engine::l5::snapshot::CapabilitySnapshot::unknown_code_sites`], derived
/// with it). A call site is unknown code when some alternative of it is unknown: it has no
/// edge, or one of its edges is an unknown alternative ([`is_unknown_alternative`]); a known
/// target or a platform-method edge beside it does not make it known. The one exception is a
/// checked run: a `Codeunit.Run` (or a codeunit variable's `Run`) whose Boolean result is used
/// ([`is_checked_run`]) runs its code in its own transaction, so its writes end with the run.
/// `primary` are the workspace callers' edges and `dependency` the dependency routines' own
/// (the two halves of a cross-app split; a single-app model has no dependency half).
///
/// In DEPENDENCY code, a targeted edge the typed cone does not carry
/// ([`crate::engine::l4::combined_graph::typed_cone_carries`] false: a `Maybe` method edge into a
/// procedure that shadows a platform method, `T.Get(RecordRef)`) is an unknown alternative too
/// (the owner's guard, sol review5): the dependency half's cone does not carry its callee's
/// writes, and master read every dependency call site as unknown code. In workspace code such a
/// site keeps master's reading (the combined graph names the callee's writes right before a
/// run); the routine holding it is seeded instead ([`UnknownFacts::cone_gaps`], sol review6).
/// The root fix, carrying those writes in the cone, is ENG-468.
///
/// Also in DEPENDENCY code only, a platform-method site whose builtin may open a write
/// transaction no fact stands for is unknown code, master's reading (sol reviews 9-12):
/// `PCallSite::unmodelled_write_txn`, from `member_catalog::builtin_write_txn_class`, where
/// known is earned per class (no AL code and no database, ENG-479's Record classes, a modelled write
/// such as `AddLink`'s or an IsolatedStorage write) and everything else stays unknown.
pub(crate) fn unknown_code_sites<'a, 'e>(
    routines: &'a [ModelRoutine],
    primary: impl IntoIterator<Item = &'e crate::program::model::calls::CallEdge>,
    dependency: impl IntoIterator<Item = &'e crate::program::model::calls::CallEdge>,
) -> HashSet<&'a str> {
    // Per site: whether some alternative is unknown (a site with no edge has no entry).
    let mut unknown: HashMap<&str, bool> = HashMap::new();
    for e in primary {
        *unknown.entry(e.callsite_id.as_str()).or_default() |= is_unknown_alternative(e);
    }
    // The dependency half's platform-method sites, for the record-builtin guard.
    let mut dependency_builtin: HashSet<&str> = HashSet::new();
    for e in dependency {
        *unknown.entry(e.callsite_id.as_str()).or_default() |= is_unknown_alternative(e)
            || match &e.target {
                CallTarget::One(_) => !crate::engine::l4::combined_graph::typed_cone_carries(e),
                // Unknown by the line above.
                CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
            };
        if e.resolution == crate::program::model::taxonomy::Resolution::Builtin {
            dependency_builtin.insert(e.callsite_id.as_str());
        }
    }
    routines
        .iter()
        .flat_map(|r| r.call_sites.iter())
        .filter(|c| {
            // `is_checked_run` reads the resolver's `checked_run` too, which also covers a
            // codeunit variable's `Ok := C.Run()` with no `OnRun` row (sol). ENG-382: an
            // undecided `Run` is no checked run, so it is unknown code: the walk makes it a
            // member call (no `ObjectRun`), its one edge has no target, and it starts nothing.
            (unknown.get(c.id.as_str()).copied().unwrap_or(true)
                || (dependency_builtin.contains(c.id.as_str()) && c.unmodelled_write_txn))
                && !is_checked_run(c, None)
        })
        .map(|c| c.id.as_str())
        .collect()
}

/// ENG-24: the label of unknown code at a call site, by its text.
pub(crate) fn pending_unknown_code(callee_text: &str) -> String {
    format!("unknown code at {callee_text}")
}

/// ENG-24: how a sibling subscriber's label starts, so a reader can tell a
/// finding that rests on one alone ([`pending_sibling`]).
pub(crate) const PENDING_SIBLING_PREFIX: &str = "possibly pending: subscriber ";

/// ENG-24: the label of another subscriber of an event a span member raises,
/// whose cone may leave a write pending. Subscribers run in an order the
/// engine does not know, so it may run before the one that reaches the run.
pub(crate) fn pending_sibling(subscriber: &str, event: &str) -> String {
    format!("{PENDING_SIBLING_PREFIX}{subscriber} of event {event} (order unknown)")
}

/// ENG-24: the label of code the same record operation runs before the span
/// member it leads to (the table's trigger, an OnBefore event's subscriber).
pub(crate) fn pending_runs_first(what: &str, name: &str, event: &str) -> String {
    format!("possibly pending: {what} {name} of {event}, which runs first")
}

/// ENG-24: what a sibling subscriber `id` may leave pending when it returns:
/// its cone without its checked runs ([`RunCleanCones`], astra round 1), and
/// whether it may at all (that, or unknown code it may reach).
pub(crate) fn sibling_pending<'a>(id: &'a str, cx: &PendingCtx<'a>) -> (Pending, bool) {
    let mut p = match cx.clean.and_then(|c| c.of(id, cx)) {
        Some(p) => (*p).clone(),
        None => {
            let mut e = Effects::default();
            e.add_cone(id, cx);
            Pending {
                tables: e.tables.into_iter().map(str::to_string).collect(),
                events: e.events.into_iter().map(str::to_string).collect(),
                other: e.other.into_iter().map(str::to_string).collect(),
                ..Default::default()
            }
        }
    };
    if let Some(Buffers { writes, .. }) = cx.buffers.and_then(|b| b.filled.get(id)) {
        for of in [&mut p.tables, &mut p.other] {
            p.undecided.extend(of.intersection(writes).cloned());
            of.retain(|t| !writes.contains(t));
        }
    }
    p.by_arm = writes_through_arm(id, cx).collect();
    p.by_arm.extend(p.arm_tables.iter().cloned());
    p = p.with_arms();
    let may = !p.tables.is_empty()
        || !p.other.is_empty()
        || cx.unknown.is_some_and(|u| u.reach.contains(id));
    (p, may)
}

/// ENG-762: the physical tables `id` may write through a configured dispatch with an operation
/// its code does not do, or only to a record it is handed. Its checked runs are not left out: that
/// may say "may" too often, never too seldom.
fn writes_through_arm(id: &str, cx: &PendingCtx<'_>) -> impl Iterator<Item = String> + use<> {
    let arms = cx.cone_derived.code_and_arms().arms;
    arms.conditional_physical_writes_of(id).into_keys()
}

pub(crate) fn forward_sites(reverse: &ReverseCallGraph) -> ForwardSites<'_> {
    let mut out: ForwardSites<'_> = HashMap::new();
    for (to, edges) in reverse {
        for e in edges {
            let site = e.callsite_id.as_deref().or(e.operation_id.as_deref());
            out.entry(e.from.as_str())
                .or_default()
                .push((site, to.as_str()));
        }
    }
    out
}

/// The physical tables and events a routine has pending.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Pending {
    pub tables: BTreeSet<String>,
    pub events: BTreeSet<String>,
    /// ENG-24: what may leave a write pending without a physical table to
    /// name, as labels a finding can show: [`PENDING_LOCK`],
    /// [`PENDING_UNRESOLVED_WRITE`], [`PENDING_STORE_WRITE`].
    pub other: BTreeSet<String>,
    /// ENG-762: physical tables written at a site in a configured dispatch's arm, which need not
    /// have run. `tables` may hold one too: then code writes it as well.
    pub arm_tables: BTreeSet<String>,
    /// ENG-762: what a called routine may have written too, only through a configured dispatch.
    /// A table of these is in a set above only when another write put it there.
    pub by_arm: BTreeSet<String>,
    /// ENG-1026: tables whose write is pending only if the routine's own caller hands it a physical
    /// record. Empty without [`PendingCtx::passed`] and [`PendingCtx::buffers`].
    pub undecided: BTreeSet<String>,
}

impl Pending {
    /// ENG-1095: whether anything here may be a write to a record that is not surely temporary.
    pub(crate) fn may_write(&self) -> bool {
        [
            &self.tables,
            &self.arm_tables,
            &self.by_arm,
            &self.undecided,
        ]
        .iter()
        .any(|s| !s.is_empty())
            || self
                .other
                .iter()
                .any(|o| o != PENDING_LOCK && o != PENDING_INCONSISTENT)
    }

    fn add_write(&mut self, table: &str, record: Handed, by_arm: bool) {
        let to = match record {
            Handed::Temporary => return,
            Handed::Buffer => &mut self.undecided,
            _ if by_arm => &mut self.arm_tables,
            Handed::Undecided => &mut self.undecided,
            Handed::Physical => &mut self.tables,
        };
        to.insert(table.to_string());
    }

    /// `arm_tables` joined into `tables`, for the readers that do not tell them apart (d8, d9
    /// and d50: ENG-778).
    pub(crate) fn with_arms(mut self) -> Self {
        self.tables.append(&mut self.arm_tables);
        self
    }
}

/// ENG-24: a `LockTable` (it opens a write transaction once a read follows).
pub(crate) const PENDING_LOCK: &str = "a LockTable";
/// ENG-24: a write whose table does not resolve (a RecordRef's, typically).
pub(crate) const PENDING_UNRESOLVED_WRITE: &str = "a write to a table that does not resolve";
/// ENG-464 (sol review10): an IsolatedStorage write
/// ([`crate::engine::l4::cone_derived::store_op_may_leave_write_pending`]).
pub(crate) const PENDING_STORE_WRITE: &str = "an IsolatedStorage write";
/// ENG-480: a table marked inconsistent by `Consistent(false)` and not cleared
/// ([`mark_open_at`]): a checked `Codeunit.Run` raises while it is marked (measured on BC
/// 28.4), though nothing is written.
pub(crate) const PENDING_INCONSISTENT: &str = "a table marked inconsistent by Consistent(false)";

/// The sites of `r` that lead to a span member (`in_span`), and whether one of
/// those edges has no site (then the whole body counts).
pub(crate) fn toward_sites<'a>(
    r: &str,
    in_span: impl Fn(&str) -> bool,
    fwd: &ForwardSites<'a>,
) -> (Vec<&'a str>, bool) {
    let mut sites = Vec::new();
    let mut unsited = false;
    for (site, to) in fwd.get(r).map_or(&[][..], Vec::as_slice) {
        if !in_span(to) {
            continue;
        }
        match site {
            Some(s) => sites.push(*s),
            None => unsited = true,
        }
    }
    (sites, unsited)
}

/// The run-wide lookups [`pending_of`] reads.
#[derive(Clone, Copy)]
pub(crate) struct PendingCtx<'a> {
    pub fwd: &'a ForwardSites<'a>,
    pub routines: &'a HashMap<&'a str, &'a ModelRoutine>,
    pub summaries: &'a HashMap<String, FullRoutineSummary>,
    pub cone_derived: &'a ConeDerivedStore,
    /// The ids with two or more rows (#160 step 11b §4.6).
    pub collided: &'a HashSet<&'a str>,
    /// The callees' cones without their checked runs; `None` counts each
    /// callee's whole cone (a caller that holds one routine's sites only).
    pub clean: Option<&'a RunCleanCones<'a>>,
    /// ENG-24: the model's unknown code ([`UnknownCode`]); `None` counts none.
    pub unknown: Option<&'a UnknownCode<'a>>,
    /// ENG-1026: what the callers of a routine hand its record parameter; `None` counts every one as
    /// physical.
    pub passed: Option<PassedTo<'a>>,
    /// ENG-1026: the buffers the detectors take the author's word for (the spans); `None` for a
    /// reader that proves (`prove`).
    pub buffers: Option<CallerBuffers<'a>>,
    /// Whether a temporary record rules a callee's write out only where the parameter is declared
    /// `temporary` ([`declares_temporary`]): the walk up the callers asks so.
    pub wants_keyword: bool,
}

/// ENG-1026: `params`: the record parameters that hold a temporary record on the author's word
/// (`DetectorArtifacts::closed_world_temp_params`); `filled`: the tables each routine writes only
/// into them (`closed_world_temp::filled_buffers`).
#[derive(Clone, Copy)]
pub(crate) struct CallerBuffers<'a> {
    pub params: &'a crate::engine::l5::closed_world_temp::ClosedWorldTempParams,
    pub filled: &'a HashMap<String, Buffers>,
}

impl<'a> PendingCtx<'a> {
    /// ENG-762: the configured arm that holds site `id` of `routine`; `None` for code (and when
    /// the reader has no unknown-code facts, which carry the sites).
    pub(crate) fn arm(&self, routine: &str, id: &str) -> Option<&'a (u16, Box<str>)> {
        self.unknown.and_then(|u| u.configured.arm(routine, id))
    }
}

/// ENG-22: the writes and events a called routine leaves pending, with every
/// checked `Codeunit.Run` in its cone left out (BC commits the run's own writes
/// when it succeeds and rolls them back when it fails: none stay pending,
/// measured on BC 28 and confirmed on Windows, engine limits L28).
///
/// Only the routines whose forward sites are known (workspace callers: the
/// primary graph) and that reach a checked run over them are walked; every
/// other routine reached counts its whole cone, so a run inside dependency
/// code still counts its writes (an over-count, never a missed write).
///
/// Not walked either: a routine with no summary, a collided id, and a routine
/// whose cone follows an edge (a typed edge with a target) that its forward
/// sites lack. So a walked routine's cone is its own writes plus its forward
/// successors' cones, and leaving a run's target out drops only what is
/// behind the run. Besides, a walked routine adds its group's residue
/// ([`Self::residue`]): the writes its cone holds that neither its group's own
/// writes nor the cone of a routine called from outside the group (a checked
/// run's target included) explain. That catches a cone fact with no edge
/// behind it; it subtracts by table, so such a fact on a table a run also
/// writes is still dropped (no such fact is known; on CDO the residue was empty
/// for every routine checked).
pub(crate) struct RunCleanCones<'a> {
    /// The routines walked: they reach a checked run over `fwd`, have a
    /// summary and one row (a collided id's edges are read through one row
    /// only, so its whole cone counts).
    walk: HashSet<&'a str>,
    /// A walked routine → its group (strongly connected over `fwd`).
    group_of: HashMap<&'a str, usize>,
    groups: Vec<Vec<&'a str>>,
    residue: std::sync::Mutex<HashMap<usize, std::sync::Arc<Effects<'a>>>>,
    memo: std::sync::Mutex<HashMap<&'a str, std::sync::Arc<Pending>>>,
}

/// Physical tables written and events published, borrowed.
#[derive(Default)]
struct Effects<'a> {
    tables: HashSet<&'a str>,
    events: HashSet<&'a str>,
    /// ENG-24: the [`Pending::other`] labels.
    other: HashSet<&'static str>,
    /// ENG-1026: [`Pending::undecided`].
    undecided: HashSet<&'a str>,
}

/// ENG-24: the [`Pending::other`] labels a cone's presence bits stand for.
fn cone_other(flags: u16) -> impl Iterator<Item = &'static str> {
    use crate::engine::l4::cone_derived::{
        MAY_PENDING_INCONSISTENT, MAY_PENDING_LOCK, MAY_PENDING_STORE_WRITE,
        MAY_PENDING_UNRESOLVED_WRITE,
    };
    [
        (MAY_PENDING_LOCK, PENDING_LOCK),
        (MAY_PENDING_UNRESOLVED_WRITE, PENDING_UNRESOLVED_WRITE),
        (MAY_PENDING_STORE_WRITE, PENDING_STORE_WRITE),
        (MAY_PENDING_INCONSISTENT, PENDING_INCONSISTENT),
    ]
    .into_iter()
    .filter(move |(bit, _)| flags & bit != 0)
    .map(|(_, label)| label)
}

/// ENG-24: the [`Pending::other`] label of one direct fact, by the shared rule.
fn fact_other(f: &crate::engine::l4::capability_cone::CapabilityFact) -> Option<&'static str> {
    if f.resource_kind == "isolated-storage" {
        return crate::engine::l4::cone_derived::store_op_may_leave_write_pending(f.op)
            .then_some(PENDING_STORE_WRITE);
    }
    if f.resource_kind != "table" || !op_may_leave_write_pending(f.op, fact_is_known_temp(f)) {
        return None;
    }
    if f.op == "lock" {
        Some(PENDING_LOCK)
    } else if f.resource_id.is_none() {
        Some(PENDING_UNRESOLVED_WRITE)
    } else {
        None
    }
}

impl<'a> Effects<'a> {
    /// A routine's whole cone (read by its own id when it has no summary).
    fn add_cone(&mut self, x: &'a str, cx: &PendingCtx<'a>) {
        let id = cx.summaries.get(x).map_or(x, |s| s.routine_id.as_str());
        let cd = cx.cone_derived;
        let code = cd.code_only();
        self.tables
            .extend(code.physical_write_ids_of(id).map(|i| cd.resolve_res(i)));
        self.events
            .extend(code.event_ids_of(id).iter().map(|i| cd.resolve_res(*i)));
        self.other.extend(cone_other(code.flags_of(id)));
    }

    /// ENG-1026: [`Self::add_cone`], with what `x` writes only into its callers' buffers undecided.
    fn add_cone_less_buffers(&mut self, x: &'a str, cx: &PendingCtx<'a>) {
        let mut cone = Effects::default();
        cone.add_cone(x, cx);
        if let Some(Buffers { writes, .. }) = cx.buffers.and_then(|b| b.filled.get(x)) {
            cone.tables.retain(|t| !writes.contains(*t));
            cone.other.retain(|o| !writes.contains(*o));
            self.undecided.extend(writes.iter().map(String::as_str));
        }
        self.tables.extend(cone.tables);
        self.events.extend(cone.events);
        self.other.extend(cone.other);
    }

    /// A routine's own physical writes and publishes; with `arm_tables`, the tables it writes
    /// in a configured arm (ENG-762) go there, and a write into a buffer of its callers is
    /// undecided (ENG-1026).
    fn add_direct(
        &mut self,
        x: &'a str,
        cx: &PendingCtx<'a>,
        mut arm_tables: Option<&mut HashSet<&'a str>>,
    ) {
        // ENG-480: a consistency mark it leaves open when it returns.
        if cx
            .routines
            .get(x)
            .is_some_and(|r| mark_open_at(r, None, true))
        {
            self.other.insert(PENDING_INCONSISTENT);
        }
        let Some(s) = cx.summaries.get(x) else {
            return;
        };
        let buffers = cx.buffers.filter(|_| arm_tables.is_some());
        for f in s.capability_facts_direct.iter() {
            let in_buffer = || {
                crate::engine::l4::capability_cone::fact_pd_index(f)
                    .zip(buffers)
                    .is_some_and(|(i, b)| b.params.contains(&(x.to_string(), i)))
            };
            match fact_other(f) {
                Some(PENDING_UNRESOLVED_WRITE) if in_buffer() => {
                    self.undecided.insert(PENDING_UNRESOLVED_WRITE);
                }
                label => self.other.extend(label),
            }
            let Some(rid) = f.resource_id.as_deref() else {
                continue;
            };
            match f.resource_kind {
                "table" if write_op_bit(f.op).is_some() && in_buffer() => {
                    self.undecided.insert(rid);
                }
                "table" if write_op_bit(f.op).is_some() && !fact_is_known_temp(f) => {
                    let at = f
                        .witness_operation_id
                        .as_deref()
                        .or(f.witness_callsite_id.as_deref());
                    match arm_tables.as_deref_mut() {
                        Some(arms) if at.is_some_and(|w| cx.arm(x, w).is_some()) => {
                            arms.insert(rid)
                        }
                        _ => self.tables.insert(rid),
                    };
                }
                "event" if f.op == "publish" => {
                    self.events.insert(rid);
                }
                _ => {}
            }
        }
    }
}

/// The site `from → to` is a checked run.
fn is_run_edge(
    from: &str,
    site: Option<&str>,
    to: &str,
    routines: &HashMap<&str, &ModelRoutine>,
) -> bool {
    let Some(site) = site else { return false };
    routines
        .get(from)
        .and_then(|r| r.call_sites.iter().find(|c| c.id == site))
        .is_some_and(|cs| is_checked_run(cs, routines.get(to).copied()))
}

impl<'a> RunCleanCones<'a> {
    /// The routines to walk (those that reach a checked run over `fwd`, with a
    /// summary and one row) and their groups.
    pub(crate) fn build(
        fwd: &'a ForwardSites<'a>,
        routines: &HashMap<&'a str, &'a ModelRoutine>,
        summaries: &HashMap<String, FullRoutineSummary>,
        collided: &HashSet<&'a str>,
        typed: &[crate::engine::l4::combined_graph::TypedEdge],
    ) -> Self {
        let mut callers: HashMap<&'a str, Vec<&'a str>> = HashMap::new();
        let mut reaches_run = HashSet::new();
        let mut queue = Vec::new();
        for (&from, outs) in fwd {
            for &(site, to) in outs {
                callers.entry(to).or_default().push(from);
                if is_run_edge(from, site, to, routines) && reaches_run.insert(from) {
                    queue.push(from);
                }
            }
        }
        while let Some(x) = queue.pop() {
            for &c in callers.get(x).map_or(&[][..], Vec::as_slice) {
                if reaches_run.insert(c) {
                    queue.push(c);
                }
            }
        }
        // Review round 4: a routine whose cone follows an edge the forward
        // sites lack is not walked. Its residue cannot tell that edge's write
        // apart from the same table behind a checked run (the residue
        // subtracts by table), so its whole cone counts.
        let mut unseen_edge: HashSet<&str> = HashSet::new();
        for e in typed {
            let Some(to) = e.to.as_deref() else {
                continue;
            };
            if reaches_run.contains(e.from.as_str())
                && !fwd
                    .get(e.from.as_str())
                    .is_some_and(|outs| outs.iter().any(|&(_, t)| t == to))
            {
                unseen_edge.insert(e.from.as_str());
            }
        }
        let walk: HashSet<&'a str> = reaches_run
            .into_iter()
            .filter(|x| {
                summaries.contains_key(*x) && !collided.contains(x) && !unseen_edge.contains(x)
            })
            .collect();
        // Groups over every forward site between walked routines (a checked
        // run's edge included: what loops back through it is one group).
        let mut nodes: Vec<String> = walk.iter().map(|x| x.to_string()).collect();
        nodes.sort();
        let edges_by_from: HashMap<String, Vec<String>> = walk
            .iter()
            .map(|&x| {
                let mut to: Vec<String> = fwd
                    .get(x)
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .filter(|(_, t)| walk.contains(t))
                    .map(|(_, t)| t.to_string())
                    .collect();
                to.sort();
                to.dedup();
                (x.to_string(), to)
            })
            .collect();
        let sccs = crate::engine::l4::scc::tarjan_scc(&crate::engine::l4::scc::SccInputGraph {
            nodes: &nodes,
            edges_by_from: &edges_by_from,
        });
        let by_name: HashMap<&str, &'a str> = walk.iter().map(|&x| (x, x)).collect();
        let groups: Vec<Vec<&'a str>> = sccs
            .sccs
            .iter()
            .map(|s| s.members.iter().map(|m| by_name[m.as_str()]).collect())
            .collect();
        let group_of = groups
            .iter()
            .enumerate()
            .flat_map(|(i, g)| g.iter().map(move |&x| (x, i)))
            .collect();
        RunCleanCones {
            walk,
            group_of,
            groups,
            residue: std::sync::Mutex::new(HashMap::new()),
            memo: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Group `g`'s residue: what its members' cones hold that neither the
    /// members' own writes nor the cone of a routine they call outside the
    /// group (over any forward site, a checked run's included) explain: the
    /// cone's facts over edges the forward sites lack.
    fn residue(&self, g: usize, cx: &PendingCtx<'a>) -> std::sync::Arc<Effects<'a>> {
        let lock = || self.residue.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(r) = lock().get(&g) {
            return r.clone();
        }
        let members = &self.groups[g];
        let mut cone = Effects::default();
        let mut known = Effects::default();
        for &x in members {
            cone.add_cone(x, cx);
            known.add_direct(x, cx, None);
            for &(_, to) in cx.fwd.get(x).map_or(&[][..], Vec::as_slice) {
                if self.group_of.get(to) != Some(&g) {
                    known.add_cone(to, cx);
                }
            }
        }
        cone.tables.retain(|t| !known.tables.contains(t));
        cone.events.retain(|e| !known.events.contains(e));
        cone.other.retain(|o| !known.other.contains(o));
        let r = std::sync::Arc::new(cone);
        lock().insert(g, r.clone());
        r
    }

    /// `callee`'s pending effects, or `None` when it is not walked (its whole
    /// cone counts).
    fn of(&self, callee: &'a str, cx: &PendingCtx<'a>) -> Option<std::sync::Arc<Pending>> {
        if !self.walk.contains(callee) {
            return None;
        }
        let lock = || self.memo.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(p) = lock().get(callee) {
            return Some(p.clone());
        }
        let mut out = Effects::default();
        let mut groups_added: HashSet<usize> = HashSet::new();
        let mut seen: HashSet<&'a str> = HashSet::new();
        // ENG-762: what only a configured arm leads to is walked after all the code, so `out`
        // holds the code's tables when the first arm is taken up.
        let mut code_tables = None;
        let mut arm_tables: HashSet<&'a str> = HashSet::new();
        let mut stack = vec![callee];
        let mut in_arms = Vec::new();
        loop {
            let x = match stack.pop() {
                Some(x) => x,
                None => {
                    let Some(x) = in_arms.pop() else { break };
                    code_tables.get_or_insert_with(|| out.tables.clone());
                    x
                }
            };
            if !seen.insert(x) {
                continue;
            }
            if !self.walk.contains(x) {
                out.add_cone_less_buffers(x, cx);
                continue;
            }
            out.add_direct(x, cx, Some(&mut arm_tables));
            let g = self.group_of[x];
            if groups_added.insert(g) {
                let r = self.residue(g, cx);
                out.tables.extend(r.tables.iter().copied());
                out.events.extend(r.events.iter().copied());
                out.other.extend(r.other.iter().copied());
            }
            for &(site, to) in cx.fwd.get(x).map_or(&[][..], Vec::as_slice) {
                if is_run_edge(x, site, to, cx.routines) || seen.contains(to) {
                    continue;
                }
                if code_tables.is_some() || site.is_some_and(|s| cx.arm(x, s).is_some()) {
                    in_arms.push(to);
                } else {
                    stack.push(to);
                }
            }
        }
        if let Some(code) = code_tables {
            arm_tables.extend(out.tables.difference(&code).copied());
            out.tables = code;
        }
        // The walk follows forward sites the cone does not (on CDO some
        // routines' sites reach writes their cone leaves out): keep only the
        // cone's, so leaving the runs out can remove a write, never add one.
        let mut cone = Effects::default();
        cone.add_cone(callee, cx);
        let out = std::sync::Arc::new(Pending {
            undecided: out
                .undecided
                .iter()
                .filter(|t| cone.tables.contains(*t) || cone.other.contains(*t))
                .map(|t| t.to_string())
                .collect(),
            arm_tables: arm_tables
                .into_iter()
                .filter(|t| cone.tables.contains(t) && !out.tables.contains(t))
                .map(str::to_string)
                .collect(),
            tables: out
                .tables
                .into_iter()
                .filter(|t| cone.tables.contains(t))
                .map(str::to_string)
                .collect(),
            events: out
                .events
                .into_iter()
                .filter(|e| cone.events.contains(e))
                .map(str::to_string)
                .collect(),
            // ENG-24: what the walk found outside the checked runs, kept only
            // where the callee's cone holds it too (as for tables).
            other: out
                .other
                .into_iter()
                .filter(|o| cone.other.contains(o))
                .map(str::to_string)
                .collect(),
            // Asked of the callee itself, by the two readers of this walk.
            by_arm: BTreeSet::new(),
        });
        lock().insert(callee, out.clone());
        Some(out)
    }
}

/// The sites of a routine that may run, in the open transaction, before any of
/// its targets ([`sites_before`]).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Before {
    /// The sites, without the targets themselves.
    pub sites: BTreeSet<String>,
    /// The order is unknown (no tree, a target the tree does not hold, or
    /// `whole_body`): `sites` is every site of the routine.
    pub all: bool,
    /// The order is known and a `Commit()` statement runs on the way to EVERY
    /// target (an earlier statement of a block that holds it, not in a branch
    /// or a loop of its own): the transaction open when the routine was
    /// entered has ended before any target is reached.
    pub committed: bool,
    /// ENG-22 review: a target may have run before itself (it sits in a loop
    /// that holds it, so an earlier pass ran it). The targets are left out of
    /// `sites` all the same; a reader that asks what is pending AT a target
    /// counts the target's own leftovers from that earlier pass.
    pub repeats: bool,
    /// ENG-382 (design §4.1): the sites of `sites` that unknown code may have committed before
    /// a target: they ran before a MAY-clear ([`sites_before_may`]'s `may`) on the way, or sit
    /// in a statement that holds one in a branch or a loop body. Empty with no `may`.
    pub open: BTreeSet<String>,
    /// ENG-382: a may-clear runs on the way to EVERY target after the last `Commit()`: the
    /// transaction open when the routine was entered may have ended.
    pub may_cleared: bool,
}

/// ENG-382: the may-clears [`walk_list`] reads and what it found: `ids` are sites that may run
/// unknown code (it may commit), `open` the sites collected before one, `cleared` whether one
/// ran on the way (since the last commit).
struct May<'m> {
    ids: &'m BTreeSet<&'m str>,
    open: BTreeSet<String>,
    cleared: bool,
    /// ENG-831: which runs out of an `if`/`case` arm reach the target, in the loop around
    /// the arm ([`Via`]): `Falls` for a statement before the target in the same pass,
    /// `Continue` for an earlier pass of a loop that holds the target ([`walk_node`]),
    /// `Any` inside a loop that does not hold it.
    via: Via,
}

static NO_MAY_IDS: std::sync::LazyLock<BTreeSet<&'static str>> =
    std::sync::LazyLock::new(BTreeSet::new);

impl May<'static> {
    /// ENG-480: no may-clears (a mark walk): [`May::add`] then adds a statement's sites as
    /// `collect_reaching` does.
    fn none() -> Self {
        May {
            ids: &NO_MAY_IDS,
            open: BTreeSet::new(),
            cleared: false,
            via: Via::Falls,
        }
    }
}

impl May<'_> {
    /// Add statement `n`'s sites (it runs before the target) to `out`, in the order they run,
    /// minding the may-clears. A may-clear that runs (a site, a condition or argument, inside a
    /// container that always runs its children: a block, `with`, `asserterror`, a `repeat`
    /// body) opens everything before it and itself (its callee's cone may write before the
    /// unknown code it reaches). A `while` condition runs again after every pass, so one there
    /// opens the body too. Of an `if` or `case`, a site is firm when some arm (or no arm, when
    /// none must run) leaves it pending after the last may-clear; one on every path clears. A
    /// loop body may not run and its passes' order is not read: one there opens the body's
    /// sites and nothing before. A statement with none closes its sites again (it ran after
    /// the last may-clear: a later pass of a loop).
    fn add(&mut self, n: &PCFNNode, out: &mut BTreeSet<String>) {
        if self.ids.is_empty() || !self.holds(n) {
            let mut own = BTreeSet::new();
            collect_reaching(n, self.via, &mut own);
            for s in &own {
                self.open.remove(s);
            }
            out.extend(own);
            return;
        }
        let leaves = kids(&n.condition_leaves);
        match n.kind.as_str() {
            "repeat" => {
                // ENG-831: an arm in the body leaves this loop, not the one around it.
                let via = std::mem::replace(&mut self.via, Via::Any);
                for c in kids(&n.children)
                    .iter()
                    .chain(kids(&n.else_children))
                    .chain(leaves)
                {
                    self.add(c, out);
                }
                self.via = via;
                return;
            }
            "while" if leaves.iter().any(|l| self.holds(l)) => {
                collect_reaching(n, self.via, out);
                self.open = out.clone();
                self.cleared = true;
                return;
            }
            _ => {}
        }
        for l in leaves {
            self.add(l, out);
        }
        for id in [&n.operation_id, &n.callsite_id].into_iter().flatten() {
            out.insert(id.clone());
            if self.ids.contains(id.as_str()) {
                self.open = out.clone();
                self.cleared = true;
            } else {
                self.open.remove(id);
            }
        }
        match n.kind.as_str() {
            "block" | "other" | "case-branch" => {
                for c in kids(&n.children).iter().chain(kids(&n.else_children)) {
                    self.add(c, out);
                }
            }
            "if" => {
                let otherwise = kids(&n.else_children);
                self.paths(&[kids(&n.children), otherwise], !otherwise.is_empty(), out);
            }
            "case" => {
                let arms: Vec<&[PCFNNode]> =
                    kids(&n.children).iter().map(std::slice::from_ref).collect();
                let exhaustive = kids(&n.children).iter().any(PCFNNode::is_case_else);
                self.paths(&arms, exhaustive, out);
            }
            _ => {
                let body = kids(&n.children).iter().chain(kids(&n.else_children));
                let mut own = BTreeSet::new();
                let via = within(n, self.via);
                for c in body {
                    collect_reaching(c, via, &mut own);
                }
                // ENG-831: a may-clear the body may run (not one only on the way to a raise).
                if own.iter().any(|s| self.ids.contains(s.as_str())) {
                    self.open.extend(own.iter().cloned());
                } else {
                    for s in &own {
                        self.open.remove(s);
                    }
                }
                out.extend(own);
            }
        }
    }

    /// One of `arms` runs (or none, unless `exhaustive`); an arm that always exits or raises
    /// never reaches the target. Each path is walked from the same start: a site is firm when
    /// it is pending and not open after some path, and `cleared` holds when it does after
    /// every path.
    fn paths(&mut self, arms: &[&[PCFNNode]], exhaustive: bool, out: &mut BTreeSet<String>) {
        let (open0, cleared0, out0) = (self.open.clone(), self.cleared, out.clone());
        let mut firm = BTreeSet::new();
        let mut cleared = true;
        let mut any = false;
        let via = self.via;
        let falls = arms.iter().copied().filter_map(|a| reaching_arm(a, via));
        for arm in falls.chain((!exhaustive).then(Vec::new)) {
            self.open = open0.clone();
            self.cleared = cleared0;
            let mut o = out0.clone();
            for c in arm {
                self.add(c, &mut o);
            }
            firm.extend(o.difference(&self.open).cloned());
            cleared &= self.cleared;
            out.extend(o);
            any = true;
        }
        if any {
            self.open = out.difference(&firm).cloned().collect();
            self.cleared = cleared;
        } else {
            self.open = open0;
            self.cleared = cleared0;
        }
    }

    /// `n`'s subtree holds a may-clear.
    fn holds(&self, n: &PCFNNode) -> bool {
        [&n.operation_id, &n.callsite_id]
            .into_iter()
            .flatten()
            .any(|id| self.ids.contains(id.as_str()))
            || kids(&n.condition_leaves)
                .iter()
                .chain(kids(&n.children))
                .chain(kids(&n.else_children))
                .any(|c| self.holds(c))
    }
}

/// The sites of `r` that may run in the open transaction before control
/// reaches any of `targets`. With no tree, a target the tree does not hold, or
/// `whole_body`, every site of `r` counts.
pub(crate) fn sites_before(r: &ModelRoutine, targets: &[&str], whole_body: bool) -> Before {
    sites_before_where(r, targets, whole_body, true)
}

/// [`sites_before`], where `commits_end` says whether `r`'s `Commit()`
/// statements end the open transaction at all. B7: a caller that knows a
/// `[CommitBehavior]` may ignore them (or turn them into errors) passes
/// `false`, and no commit then clears what ran before it
/// ([`crate::engine::l5::commit_scope::CbGraph::commit_surely_runs`]).
pub(crate) fn sites_before_where(
    r: &ModelRoutine,
    targets: &[&str],
    whole_body: bool,
    commits_end: bool,
) -> Before {
    sites_before_may(r, targets, whole_body, commits_end, &BTreeSet::new())
}

/// [`sites_before_where`], where the sites `may` may run unknown code, which may commit
/// (ENG-382, design §4.1): a MAY-clear. What ran before one is [`Before::open`], and
/// [`Before::may_cleared`] says one ran on the way to every target. With no `may`, the same
/// answer as [`sites_before_where`] (its other readers see no change).
pub(crate) fn sites_before_may(
    r: &ModelRoutine,
    targets: &[&str],
    whole_body: bool,
    commits_end: bool,
    may: &BTreeSet<&str>,
) -> Before {
    let mut sites: BTreeSet<String> = BTreeSet::new();
    let mut open: BTreeSet<String> = BTreeSet::new();
    let mut may_cleared = !targets.is_empty() && !may.is_empty();
    let mut all = whole_body || r.statement_tree.is_none();
    let mut committed = !targets.is_empty();
    // ENG-22: the platform's `IsInWriteTransaction()` calls join the commit
    // ids (call-site ids never collide with operation ids), so
    // `if IsInWriteTransaction() then Commit();` reads as a `Commit()`
    // ([`is_guarded_commit`]); under a `[CommitBehavior]` that stops commits
    // (`commits_end` false) it ends nothing either.
    let commits = if commits_end {
        commit_ids(r)
    } else {
        BTreeSet::new()
    };
    if let Some(tree) = &r.statement_tree
        && !all
    {
        for t in targets {
            let mut before = BTreeSet::new();
            let mut cleared = false;
            // ENG-479: an operation on a call's result or a FieldRef
            // (`<cs>/callresult`) is no statement site: it runs at its call site.
            let at = statement_site(t);
            let mut m = May {
                ids: may,
                open: BTreeSet::new(),
                cleared: false,
                via: Via::Falls,
            };
            if !walk_list(
                std::slice::from_ref(tree),
                at,
                &commits,
                &mut before,
                &mut cleared,
                &mut m,
            ) {
                all = true;
                break;
            }
            committed &= cleared;
            may_cleared &= m.cleared;
            sites.extend(before);
            open.extend(m.open);
        }
    }
    if all {
        // The order is not read: every site may run before a may-clear.
        may_cleared = false;
        open.clear();
        committed = false;
        sites.clear();
        if let Some(tree) = &r.statement_tree {
            collect(tree, &mut sites);
        }
        sites.extend(r.call_sites.iter().map(|c| c.id.clone()));
        sites.extend(r.operation_sites.iter().map(|o| o.id.clone()));
    }
    // A call toward the Commit is never this routine's own pending write, even
    // when a loop runs it earlier: what it reaches is the span member's to
    // count (its writes before ITS call toward the Commit), and its whole cone
    // also holds the Commit and everything after it.
    // ENG-852: whether a loop ran it earlier is asked of its place, as the walk above does: an
    // operation on a call's result is in no tree under its own id.
    let repeats = targets.iter().any(|t| sites.contains(statement_site(t)));
    for t in targets {
        sites.remove(*t);
    }
    open.retain(|s| sites.contains(s));
    Before {
        sites,
        all,
        committed,
        repeats,
        open,
        may_cleared,
    }
}

/// [`sites_before`] over every row of a routine id that reaches one of
/// `targets`: `(row, the targets it holds, its sites before them)`.
///
/// Engine limits B2 (per-arm ids): a routine declared in two `#if` arms is
/// two rows, and each arm holds only its own call sites, so a target is in one
/// arm's tree. Reading the id's last row alone missed arm A's targets, fell
/// back to arm B's whole body and lost arm A's writes before its call toward
/// the Commit. Each row that holds a target (or every row, when an edge has no
/// site) is read with its own targets; a row that holds none does not reach
/// the Commit through this member in its build. With one row, or when no row
/// holds a target, `rows`' last row is read as before. `commits_end` as in
/// [`sites_before_where`].
pub(crate) fn rows_before<'r, 't>(
    rows: &[&'r ModelRoutine],
    targets: &[&'t str],
    unsited: bool,
    commits_end: bool,
) -> Vec<(&'r ModelRoutine, Vec<&'t str>, Before)> {
    let Some(&last) = rows.last() else {
        return Vec::new();
    };
    if rows.len() > 1 {
        let parts: Vec<_> = rows
            .iter()
            .filter_map(|&r| {
                let own: Vec<&'t str> = targets
                    .iter()
                    .copied()
                    .filter(|t| crate::program::model::projection::row_holds_site(r, t))
                    .collect();
                (unsited || !own.is_empty()).then(|| {
                    let before = sites_before_where(r, &own, unsited, commits_end);
                    (r, own, before)
                })
            })
            .collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    let before = sites_before_where(last, targets, unsited, commits_end);
    vec![(last, targets.to_vec(), before)]
}

/// What `r` has pending when control reaches any of `targets`: the effects of
/// `before`, which [`sites_before`] computed over the same `targets`.
pub(crate) fn pending_of(
    r: &ModelRoutine,
    before: &Before,
    targets: &[&str],
    cx: &PendingCtx<'_>,
) -> Pending {
    pending_of_written(r, before, targets, &BTreeSet::new(), true, cx)
}

/// [`pending_of`], where the record operations at `written` (targets) have
/// written before the span member they lead to runs (an OnAfter table event's
/// subscriber): their own writes count, their callees still do not. `commits_end` as in
/// [`sites_before_where`], for the consistency marks (`before` was read with the same).
pub(crate) fn pending_of_written(
    r: &ModelRoutine,
    before: &Before,
    targets: &[&str],
    written: &BTreeSet<&str>,
    commits_end: bool,
    cx: &PendingCtx<'_>,
) -> Pending {
    // ENG-480: a consistency mark of `r` still open at a target (anywhere, when the order is
    // not known) is pending there.
    let marked = if before.all {
        has_mark_site(r)
    } else {
        targets
            .iter()
            .any(|t| mark_open_at(r, Some(t), commits_end))
    };
    let target_list = targets;
    let targets: BTreeSet<&str> = targets.iter().copied().collect();
    // ENG-762: the arm that holds every target: whoever gets to one ran this arm, so what the
    // arm wrote before it is certain. `None` when the order is not known.
    let mut arms = targets.iter().map(|t| cx.arm(&r.id, t));
    let own_arm = match arms.next() {
        Some(first) if !before.all && arms.all(|a| a == first) => first,
        _ => None,
    };
    let mut out = effects(r, &before.sites, &targets, written, own_arm, cx);
    if marked {
        out.other.insert(PENDING_INCONSISTENT.to_string());
    }
    // ENG-480 (sol r1 P1-1): a guarded commit ends `before` but not a callee's mark (probe rows
    // H and N): read the callees' marks again over the sites only a `Commit()` statement ends.
    if !before.all
        && !out.other.contains(PENDING_INCONSISTENT)
        && r.call_sites.iter().any(|c| c.write_txn_query)
    {
        let sites = mark_sites_before(r, target_list, commits_end);
        if effects(r, &sites, &targets, written, own_arm, cx)
            .other
            .contains(PENDING_INCONSISTENT)
        {
            out.other.insert(PENDING_INCONSISTENT.to_string());
        }
    }
    out
}

/// ENG-480 (sol r1 P1-1): the sites of `r` that may run before one of `targets` with only a
/// `Commit()` statement (with `commits_end`) ending what ran before it. A guarded commit
/// (`if IsInWriteTransaction() then Commit()`) ends nothing here: with only a mark set it
/// does not run (probe row N). Every site when a target is not in the tree.
pub(crate) fn mark_sites_before(
    r: &ModelRoutine,
    targets: &[&str],
    commits_end: bool,
) -> BTreeSet<String> {
    let commits: BTreeSet<&str> = r
        .operation_sites
        .iter()
        .filter(|o| commits_end && o.kind == "commit")
        .map(|o| o.id.as_str())
        .collect();
    let mut sites = BTreeSet::new();
    let Some(tree) = &r.statement_tree else {
        return sites_before(r, &[], true).sites;
    };
    for t in targets {
        let ends = |n: &PCFNNode| is_commit(n, &commits);
        let ends = Ends {
            ends: &ends,
            blocks: true,
        };
        let at = statement_site(t);
        // A fresh set per target (sol r2 1): a commit on one target's route must not erase
        // the sites found on another's.
        let mut one = BTreeSet::new();
        let tree: &[PCFNNode] = std::slice::from_ref(tree);
        if !walk_list_by(tree, at, ends, &mut one, &mut false, &mut May::none()) {
            return sites_before(r, &[], true).sites;
        }
        sites.extend(one);
    }
    for t in targets {
        sites.remove(*t);
    }
    sites
}

/// The statement site an operation or call `id` runs at: an XmlPort import's own operations at
/// the import, one on a call's result or a FieldRef at its call site.
pub(crate) fn statement_site(id: &str) -> &str {
    let id = crate::program::model::program_calls::dataset_op_callsite(id).unwrap_or(id);
    crate::program::model::workspace::field_ref_op_call_site(id).unwrap_or(id)
}

/// ENG-24: the label of unknown code reached through a call, by its text.
pub(crate) fn pending_unknown_code_behind(callee_text: &str) -> String {
    format!("unknown code behind {callee_text}")
}

/// ENG-1026: the record a write goes to, by what is known of who hands it over. The surest one of
/// several is the largest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Handed {
    Temporary,
    Undecided,
    /// A parameter the detectors take for a temporary one ([`CallerBuffers`]).
    Buffer,
    Physical,
}

/// What a routine's callers hand its record parameter, by the routine's id and the parameter's index.
pub(crate) type PassedTo<'a> = &'a dyn Fn(&str, u32) -> Handed;

impl Handed {
    /// The record of `state` in `routine`. Only a parameter's is ever undecided: a write on a record
    /// the model knows nothing of counts, as everywhere.
    pub(crate) fn of(
        state: Option<&PTempState>,
        routine: &str,
        passed: Option<PassedTo<'_>>,
    ) -> Self {
        match state.map(TempStateKind::from_p_temp_state) {
            Some(TempStateKind::Known(true)) => Handed::Temporary,
            Some(TempStateKind::ParameterDependent(i)) => {
                passed.map_or(Handed::Physical, |f| f(routine, i))
            }
            _ => Handed::Physical,
        }
    }
}

/// `e` as the search for what callers hand over reads it.
fn handing_call<'a>(
    calls: &crate::program::model::calls::ResolvedCalls,
    e: &'a crate::program::model::calls::CallEdge,
) -> Option<crate::engine::l5::closed_world_temp::Call<'a>> {
    Some(crate::engine::l5::closed_world_temp::Call {
        from: &e.from,
        to: match &e.target {
            CallTarget::One(to) => to,
            // No resolved site: `UnresolvedCalls` holds what it may call.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => return None,
        },
        kind: e.dispatch_kind.as_str(),
        callsite_id: Some(&e.callsite_id),
        operation_id: Some(&e.operation_id),
        // Nor does a call that may run the platform's method instead prove a record temporary.
        configured: calls.configured.arm(&e.from, &e.callsite_id).is_some()
            || !crate::engine::l4::combined_graph::typed_cone_carries(e),
        followed: false,
    })
}

/// ENG-1092: those of `asked`, parameters of `local` procedures, that are handed a temporary record in
/// every call. Read before the cross-app cut: every call of a loaded routine is there, and
/// `callers_left_out` names the routines with one that is not loaded. Only a `local` procedure's callers
/// are all known, so a parameter that comes through any other routine is not proven.
pub(crate) fn always_handed_temporary<'a>(
    model: &'a crate::program::model::workspace::Model,
    asked: &HashSet<(&'a str, u32)>,
    callers_left_out: &HashSet<String>,
) -> HashSet<(&'a str, u32)> {
    use crate::engine::l5::closed_world_temp::{UnresolvedCalls, passed, passed_to_params};
    use crate::program::model::taxonomy::DispatchKind;
    let rows = &model.workspace.routines;
    let edges = (model.calls.all_edges()).expect("asked before the cross-app cut");
    // Their own objects hold every caller that counts, up to the first routine that is not `local`.
    let ids: HashSet<&str> = asked.iter().map(|&(r, _)| r).collect();
    let asking = rows.iter().filter(|r| ids.contains(r.id.as_str()));
    let objects: HashSet<&str> = asking.map(|r| r.object_id.as_str()).collect();
    let own = || {
        rows.iter()
            .filter(|r| objects.contains(r.object_id.as_str()))
    };
    let own_edges = || {
        edges
            .iter()
            .filter(|e| objects.contains(rows[e.from_ix.get()].object_id.as_str()))
    };
    // A call with a target among several is no caller of a `local` procedure beside them: no interface
    // reaches one. The edge of an event the platform raises says nothing about the call's own target.
    let one = |e: &'a crate::program::model::calls::CallEdge| match &e.target {
        CallTarget::One(to) => Some(to.as_str()),
        // Not resolved: `unresolved` holds what it may call.
        CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
    };
    let resolved: HashSet<&str> = own_edges()
        .filter(|&e| one(e).is_some() && e.dispatch_kind != DispatchKind::PlatformEvent)
        .map(|e| e.callsite_id.as_str())
        .collect();
    // The arms of a caller split by `#if` may pass different records.
    let from_split: HashSet<&str> = own_edges()
        .filter(|e| rows[e.from_ix.get()].body_is_split())
        .filter_map(one)
        .collect();
    let unresolved = UnresolvedCalls::among(own(), &resolved, &model.calls.platform_sites);
    let unseen = |r: &ModelRoutine| {
        let all_seen = r.widest_access() == Some("local")
            && !callers_left_out.contains(&r.id)
            && !from_split.contains(r.id.as_str())
            && !unresolved.may_call(r)
            && !model.may_have_unseen_caller(r);
        if all_seen { 0 } else { passed::UNSEEN }
    };
    let calls: Vec<_> = own_edges()
        .filter_map(|e| handing_call(&model.calls, e))
        .collect();
    let all = passed_to_params(
        asked.iter().copied(),
        &own().map(|r| (r.id.as_str(), r)).collect(),
        &crate::program::model::projection::ArmRows::build_from(own()),
        &crate::program::model::workspace::table_by_id_preferring_real(&model.workspace.tables),
        &calls,
        &unseen,
    );
    // Not `Passed::doubted`: that is a doubt whether the record may be temporary too.
    asked
        .iter()
        .filter(|p| all.real.get(p) == Some(&passed::TEMPORARY))
        .copied()
        .collect()
}

/// ENG-1026: what the callers of each routine hand its record parameters, for the whole model: physical
/// once one of them does, temporary only when all do, none is unseen and the parameter is declared
/// `temporary` ([`declares_temporary`]), undecided otherwise.
#[derive(Debug, Default)]
pub(crate) struct HandedRecords {
    /// By routine id: the parameter's index (a table method's `Rec` is [`RECEIVER_PARAM_INDEX`]) and
    /// what each caller hands it, together ([`passed`](crate::engine::l5::closed_world_temp::passed):
    /// `PHYSICAL` alone is every caller seen, none unclear). Undecided ones are left out.
    decided: HashMap<String, Vec<(u32, u8)>>,
    /// ENG-1073, by routine id: the parameters every caller hands the same, with no doubt left: no call
    /// that did not resolve, no expression and no lost code may be one more caller, of the routine or of
    /// one that hands its own parameter on to it, and no copy on the way may be of a temporary record.
    alike: HashMap<String, Vec<(u32, Handed)>>,
    /// ENG-1104: see [`Self::settled_temporary`].
    settled: HashSet<(String, u32)>,
}

impl HandedRecords {
    /// ENG-1104: parameter `i` of `routine` (its id) gets a temporary record whoever calls: every
    /// caller hands it one, and neither the routine nor any its record comes through may be called by
    /// another app, the platform or code that is not seen.
    fn settled_temporary(&self, routine: &str, i: u32) -> bool {
        self.settled.contains(&(routine.to_string(), i))
    }

    /// ENG-1073: the parameters of `routine` that every caller hands a temporary record, or every caller a
    /// physical one, by index. A public procedure may still have callers in another app.
    pub(crate) fn alike(&self, routine: &str) -> &[(u32, Handed)] {
        self.alike.get(routine).map_or(&[], Vec::as_slice)
    }

    /// `model`'s, built on the first read and kept with `det`, which must be of the same view (as
    /// [`UnknownCode::kept`]): a refreshed revision has a new `det`.
    pub(crate) fn kept<'d>(
        model: &crate::program::model::workspace::Model,
        det: &'d crate::engine::l5::detector_context::DetectorArtifacts,
    ) -> &'d Self {
        det.handed_records
            .get_or_init(|| Self::build(model, &det.cone))
    }

    pub(crate) fn of(&self, routine: &str, i: u32) -> Handed {
        use crate::engine::l5::closed_world_temp::passed;
        let of = self.decided.get(routine).into_iter().flatten();
        match of.copied().find(|&(p, _)| p == i) {
            Some((_, passed::TEMPORARY)) => Handed::Temporary,
            Some(_) => Handed::Physical,
            None => Handed::Undecided,
        }
    }

    /// ENG-1281: whether every caller seen hands parameter `i` of `routine` a physical record, where
    /// [`Self::of`] is content with one of them.
    pub(crate) fn only_physical(&self, routine: &str, i: u32) -> bool {
        use crate::engine::l5::closed_world_temp::passed;
        let of = self.decided.get(routine).into_iter().flatten();
        of.copied().any(|(p, by)| {
            p == i
                && by & passed::PHYSICAL != 0
                && by & (passed::TEMPORARY | passed::UNNAMED | passed::UNCERTAIN) == 0
        })
    }

    /// `cone`: every caller's typed edges. A cross-app model's own calls are the workspace callers' only,
    /// so what dependency code hands over is read there. Not all of that code is read, nor is each of
    /// its calls typed: a dependency's routine always counts as having an unseen caller.
    pub(crate) fn build(
        model: &crate::program::model::workspace::Model,
        cone: &[crate::engine::l4::combined_graph::TypedEdge],
    ) -> Self {
        Self::build_for(model, cone, |_| true)
    }

    /// [`Self::build`] for the routines `asks` names (and those their records come through).
    fn build_for(
        model: &crate::program::model::workspace::Model,
        cone: &[crate::engine::l4::combined_graph::TypedEdge],
        asks: impl Fn(&ModelRoutine) -> bool,
    ) -> Self {
        use crate::engine::l5::closed_world_temp::{
            Call, UnresolvedCalls, passed, passed_to_params,
        };
        let calls = &model.calls;
        let rows = &model.workspace.routines;
        // Class P: the LAST row of an id.
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let edges: Vec<Call<'_>> = calls
            .kept_edges()
            .iter()
            .filter_map(|e| handing_call(calls, e))
            .chain(
                cone.iter()
                    .filter(|e| by_id.get(e.from.as_str()).is_some_and(|r| !calls.keeps(r)))
                    .filter_map(|e| Call::typed(e, false)),
            )
            .collect();
        let asked = rows.iter().filter(|r| asks(r)).flat_map(|r| {
            let of = r.record_variables.iter().filter_map(|v| {
                let own = v.is_receiver.then_some(RECEIVER_PARAM_INDEX);
                own.or(v.parameter_index)
            });
            of.map(|i| (r.id.as_str(), i))
        });
        let varying = UnresolvedCalls::varying(rows);
        let ws = &model.workspace;
        let declaring = crate::program::model::declaring::DeclaringObjects::new(&ws.objects);
        let own = |o: &crate::program::model::workspace::ModelObject| {
            model.object_role(o) == crate::program::model::role::Role::Primary
        };
        // A call that did not resolve may be one more caller. An interface call may have an edge to one
        // implementation and none to another.
        let mut resolved: HashSet<&str> = edges.iter().filter_map(|e| e.callsite_id).collect();
        for e in calls.kept_edges() {
            if is_unknown_alternative(e) {
                resolved.remove(e.callsite_id.as_str());
            }
        }
        let kept = rows.iter().filter(|r| calls.keeps(r));
        let unresolved = UnresolvedCalls::among(kept, &resolved, &calls.platform_sites);
        // `may_have_unseen_caller` asks whether lost code may run from elsewhere; here it is enough that
        // it may call: any lost routine may call one that is not `local`.
        let any_lost = !model.events.graph.lost_code.files.is_empty();
        let missed = |r: &ModelRoutine| {
            !calls.keeps(r)
                || varying.may_call(r)
                || unresolved.may_call(r)
                || model.may_have_unseen_caller(r)
                || (any_lost && r.widest_access() != Some("local"))
        };
        // A dependency may also run a workspace routine, through an interface: its call is not read,
        // or it ships no source at all.
        let may_run = crate::engine::l5::detectors::dependency_may_run_test(ws);
        let may_run_otherwise =
            crate::engine::l5::detectors::dependency_may_run_but_by_own_interfaces(ws, own);
        // `decided` still doubts a call through our own interface (ENG-1093); `alike` need not.
        // With a dependency not loaded, one name may be its interface and ours.
        let unseen = |r: &ModelRoutine| {
            if missed(r) {
                passed::UNSEEN
            } else if !calls.misses_dependency_calls() || !may_run(declaring.of(r), r) {
                0
            } else if calls.dependencies_left_out || may_run_otherwise(declaring.of(r), r) {
                passed::UNSEEN
            } else {
                passed::OWN_INTERFACE
            }
        };
        // ENG-1104: the platform runs a trigger, a subscriber, a test and a test's handler.
        let by_platform = |r: &ModelRoutine| {
            let mut of = r.attributes_parsed.iter();
            r.kind != "procedure"
                || of.any(|a| crate::analysis::is_framework_invocation_attribute(&a.name))
        };
        // ... and another app what is not closed to it (as `detectors::owner_is_judged`).
        let implements_member = crate::engine::l5::detectors::interface_member_test(ws);
        let by_another_app = |r: &ModelRoutine| match r.widest_access() {
            Some("local") => false,
            Some("internal") => {
                let app = r.app_guid.to_ascii_lowercase();
                model.friended_apps.contains(&app)
                    || implements_member(declaring.of(r), r)
                        != crate::engine::l5::detectors::IfaceMember::No
            }
            _ => true,
        };
        let outside = |r: &ModelRoutine| match by_platform(r) || by_another_app(r) {
            true => passed::OUTSIDE,
            false => 0,
        };
        let all = passed_to_params(
            asked,
            &by_id,
            &crate::program::model::projection::ArmRows::build(rows),
            &crate::program::model::workspace::table_by_id_preferring_real(&model.workspace.tables),
            &edges,
            &|r| unseen(r) | outside(r),
        );
        let doubted = all.doubted();
        let mut decided: HashMap<String, Vec<(u32, u8)>> = HashMap::new();
        let mut alike: HashMap<String, Vec<(u32, Handed)>> = HashMap::new();
        let mut settled = HashSet::new();
        for ((routine, i), b) in all.real {
            let keyword = || by_id.get(routine).is_some_and(|r| declares_temporary(r, i));
            if b == passed::TEMPORARY {
                settled.insert((routine.to_string(), i));
            }
            let b = b & !passed::OUTSIDE;
            if b == passed::TEMPORARY && keyword() || b & passed::PHYSICAL != 0 {
                decided.entry(routine.to_string()).or_default().push((i, b));
            }
            let same = match b & !passed::OWN_INTERFACE {
                passed::TEMPORARY => Handed::Temporary,
                passed::PHYSICAL => Handed::Physical,
                _ => continue,
            };
            if !doubted.contains(&(routine, i)) {
                alike
                    .entry(routine.to_string())
                    .or_default()
                    .push((i, same));
            }
        }
        Self {
            decided,
            alike,
            settled,
        }
    }
}

/// ENG-1104: [`HandedRecords::settled_temporary`] for a table answer about `roots` (stable ids), built
/// when the first of their writes needs it.
pub(crate) struct SettledParams<'a> {
    model: &'a crate::program::model::workspace::Model,
    /// The relation's typed edges ([`HandedRecords::build`]).
    cone: &'a [crate::engine::l4::combined_graph::TypedEdge],
    roots: HashSet<&'a str>,
    built: std::cell::OnceCell<HandedRecords>,
}

impl<'a> SettledParams<'a> {
    pub(crate) fn new(
        model: &'a crate::program::model::workspace::Model,
        cone: &'a [crate::engine::l4::combined_graph::TypedEdge],
        roots: impl Iterator<Item = &'a str>,
    ) -> Self {
        Self {
            model,
            cone,
            roots: roots.collect(),
            built: std::cell::OnceCell::new(),
        }
    }

    /// Whether `root`'s parameter `i` is declared `temporary` and settled, in every row of its stable
    /// id (`#if` arms).
    pub(crate) fn temporary(&self, root: &str, i: u32) -> bool {
        let rows = &self.model.workspace.routines;
        let mut of = rows
            .iter()
            .filter(|r| r.stable_routine_id == root)
            .peekable();
        of.peek().is_some()
            && of.all(|r| {
                declares_temporary(r, i)
                    && self
                        .built
                        .get_or_init(|| {
                            HandedRecords::build_for(self.model, self.cone, |r| {
                                self.roots.contains(r.stable_routine_id.as_str())
                            })
                        })
                        .settled_temporary(&r.id, i)
            })
    }
}

/// Whether parameter `i` of `r` is declared `temporary`. Only then does a temporary record rule a write
/// out for the callers question: without the keyword the write stays undecided, because the search
/// still misses what an earlier row of a page leaves open (ENG-1111).
fn declares_temporary(r: &ModelRoutine, i: u32) -> bool {
    let mut of = r.parameters.iter();
    of.any(|p| p.index == i && p.declared_temporary)
}

/// ENG-1026: the tables `callee` writes only through its parameters, with the records of each that
/// `r`'s call `cs` hands it. Absent: a write may be the callee's own, whoever calls it.
pub(crate) fn written_through_arguments<'a>(
    r: &ModelRoutine,
    cs: &PCallSite,
    callee: &ModelRoutine,
    cx: &PendingCtx<'a>,
) -> HashMap<&'a str, Handed> {
    let mut handed: HashMap<&str, Handed> = HashMap::new();
    let store = cx.cone_derived;
    let written = store.code_only().written_parameters(&callee.id);
    // An argument the engine does not follow (an array's element, any one under a `with`) may be a
    // temporary record. The detectors count it, unless the author calls the parameter temporary.
    let not_followed = |table: &str| match cx.buffers {
        Some(b) => match b.filled.get(&callee.id) {
            Some(f) if f.writes.contains(table) => Handed::Buffer,
            _ => Handed::Physical,
        },
        None => Handed::Undecided,
    };
    for v in &callee.record_variables {
        let i = if v.is_receiver {
            Some(RECEIVER_PARAM_INDEX)
        } else {
            v.parameter_index
        };
        let (Some(table), Some(i)) = (v.table_id.as_deref(), i) else {
            continue;
        };
        // One it only reads says nothing of what it writes.
        if !written.contains(&i) {
            continue;
        }
        let state = cs.source_temp_state_for(i);
        let record = match state.map(TempStateKind::from_p_temp_state) {
            None | Some(TempStateKind::Unknown) => not_followed(table),
            Some(_) => match Handed::of(state, &r.id, cx.passed) {
                Handed::Temporary if cx.wants_keyword && !declares_temporary(callee, i) => {
                    Handed::Undecided
                }
                h => h,
            },
        };
        let all = handed.entry(table).or_insert(record);
        *all = record.max(*all);
    }
    // An array of records has no record variable, so it may be of any of these tables.
    let through_array = callee.parameters.iter().any(|p| {
        written.contains(&p.index) && crate::record_ops::array_element_type(&p.type_text).is_some()
    });
    store
        .code_only()
        .written_only_through_parameters(&callee.id)
        .map(|id| store.resolve_res(id))
        .filter_map(|t| {
            let array = through_array.then(|| not_followed(t));
            Some((t, handed.get(t).copied().max(array)?))
        })
        .collect()
}

/// The effects of `sites` in `r`: its own physical writes and published events
/// there, plus each called routine's whole cone, except behind a checked
/// `Codeunit.Run` (its own transaction). A `target` (a call toward the Commit)
/// adds only the event it raises itself: the raise happens before the
/// subscriber that commits runs, while the callee's own writes are that span
/// member's to count. What a site in a configured arm writes goes to
/// [`Pending::arm_tables`], except in `own_arm`, the arm the targets lie in (ENG-762).
fn effects(
    r: &ModelRoutine,
    sites: &BTreeSet<String>,
    targets: &BTreeSet<&str>,
    written: &BTreeSet<&str>,
    own_arm: Option<&(u16, Box<str>)>,
    cx: &PendingCtx<'_>,
) -> Pending {
    let by_arm_only = |w: &str| cx.arm(&r.id, w).is_some_and(|a| Some(a) != own_arm);
    let PendingCtx {
        fwd,
        routines,
        summaries,
        cone_derived,
        collided,
        clean,
        unknown,
        passed,
        buffers,
        wants_keyword: _,
    } = *cx;
    // ENG-479: whether site `w` is before the target. An operation on a call's
    // result or a FieldRef (`<cs>/callresult`, `<cs>/fieldref`) is never a
    // statement site: it is before when its call site is, unless it is itself
    // a target (its own trigger leads to the Commit: that cone is the span
    // member's to count, as for a variable's operation).
    let before = |w: &str| {
        sites.contains(w)
            || statement_site(w) != w && sites.contains(statement_site(w)) && !targets.contains(w)
    };
    // Built once: a body may have hundreds of calls, and every site below asks for one.
    let calls: std::cell::OnceCell<HashMap<&str, &PCallSite>> = std::cell::OnceCell::new();
    let call_at = |site: &str| {
        let calls = calls.get_or_init(|| {
            let mut first = HashMap::new();
            for c in &r.call_sites {
                first.entry(c.id.as_str()).or_insert(c);
            }
            first
        });
        calls.get(site).copied()
    };
    let mut out = Pending::default();
    // ENG-24: unknown code before the target (a call no edge resolves): it may
    // write. A call into a routine that may reach unknown code (not through a
    // checked run) is labeled by its own text.
    if let Some(unknown) = unknown {
        for cs in &r.call_sites {
            if sites.contains(&cs.id) && unknown.is_unknown_site(&cs.id) {
                out.other.insert(pending_unknown_code(&cs.callee_text));
            }
        }
        for &(site, to) in fwd.get(r.id.as_str()).map_or(&[][..], Vec::as_slice) {
            let Some(site) = site.filter(|s| before(s)) else {
                continue;
            };
            if !unknown.reach.contains(to) {
                continue;
            }
            // A call site, or a record operation whose trigger or table
            // event's subscriber reaches unknown code (Fable round 2).
            let text = match call_at(site) {
                Some(cs) if is_checked_run(cs, routines.get(to).copied()) => continue,
                Some(cs) => cs.callee_text.clone(),
                None => match r.record_operations.iter().find(|o| o.id == site) {
                    Some(o) => format!("{}.{}", o.record_variable_name, o.op),
                    None => continue,
                },
            };
            out.other.insert(pending_unknown_code_behind(&text));
        }
    }
    if let Some(s) = summaries.get(&r.id) {
        // A collided id's direct facts are the union of its rows' facts (rows
        // that share site ids, or `#if` arms each with their own, engine
        // limits B2): a sited fact is this row's only if the row itself makes
        // it (#160 step 11b §4.6, every piece of a key from one row).
        // (Only a collided id's rows compute it, sorted for the lookup.)
        let own = collided.contains(r.id.as_str()).then(|| {
            let mut own = crate::engine::l4::capability_cone::direct_facts_for_routine(r, &[]).0;
            own.sort();
            own
        });
        for f in s.capability_facts_direct.iter() {
            let at = f
                .witness_operation_id
                .as_ref()
                .or(f.witness_callsite_id.as_ref());
            if at.is_some()
                && own
                    .as_ref()
                    .is_some_and(|own| own.binary_search(f).is_err())
            {
                continue;
            }
            // A fact with no site is the routine's own, at its entry (a
            // publisher's `publish`): before any target.
            // A target that is not ALSO before itself (a loop) adds its event
            // only, unless its operation has written by then (`written`).
            // ENG-479: an operation on a call's result sits at its call site
            // (`before`); `targets` and `written` know it by its own id.
            let at = at.map(String::as_str);
            let at_target =
                at.is_some_and(|w| !before(w) && targets.contains(w) && !written.contains(w));
            if at.is_some_and(|w| !before(w) && !written.contains(w)) && !at_target {
                continue;
            }
            // ENG-24: the shared rule's cases with no physical table to name:
            // a `LockTable`, and a write whose table does not resolve.
            if !at_target && let Some(label) = fact_other(f) {
                let buffer = label == PENDING_UNRESOLVED_WRITE
                    && buffers.is_some_and(|b| {
                        crate::engine::l4::capability_cone::fact_pd_index(f)
                            .is_some_and(|i| b.params.contains(&(r.id.clone(), i)))
                    });
                let of = if buffer {
                    &mut out.undecided
                } else {
                    &mut out.other
                };
                of.insert(label.to_string());
            }
            let Some(rid) = f.resource_id.as_deref() else {
                continue;
            };
            match f.resource_kind {
                "table" if !at_target && write_op_bit(f.op).is_some() && !fact_is_known_temp(f) => {
                    let record = crate::engine::l4::capability_cone::fact_pd_index(f)
                        .zip(passed)
                        .map_or(Handed::Physical, |(i, passed)| passed(&r.id, i));
                    out.add_write(rid, record, at.is_some_and(by_arm_only));
                }
                "event" if f.op == "publish" => {
                    out.events.insert(rid.to_string());
                }
                _ => {}
            }
        }
    }
    for (site, to) in fwd.get(r.id.as_str()).map_or(&[][..], Vec::as_slice) {
        let Some(site) = site else { continue };
        if !before(site) {
            continue;
        }
        let cs = call_at(site);
        let row = routines.get(*to).copied();
        if cs.is_some_and(|cs| is_checked_run(cs, row)) {
            continue;
        }
        let Some(callee) = summaries.get(*to) else {
            continue;
        };
        let filled = buffers.and_then(|b| b.filled.get(*to));
        let fills = |t: &String| filled.is_some_and(|f| f.writes.contains(t));
        out.by_arm
            .extend(writes_through_arm(&callee.routine_id, cx));
        let handed = cs.zip(row).map_or_else(HashMap::new, |(cs, row)| {
            written_through_arguments(r, cs, row, cx)
        });
        let record = |t: &str| handed.get(t).copied().unwrap_or(Handed::Physical);
        let by_arm = by_arm_only(site);
        if let Some(p) = clean.and_then(|c| c.of(to, cx)) {
            for t in &p.tables {
                out.add_write(t, record(t), by_arm);
            }
            out.arm_tables.extend(p.arm_tables.iter().cloned());
            out.events.extend(p.events.iter().cloned());
            let undecided = p.undecided.iter();
            let undecided = undecided.filter(|t| record(t) != Handed::Temporary);
            out.undecided.extend(undecided.cloned());
            let (buffer, stored): (Vec<_>, Vec<_>) = p.other.iter().cloned().partition(fills);
            out.undecided.extend(buffer);
            out.other.extend(stored);
            continue;
        }
        let code = cone_derived.code_only();
        for id in code.physical_write_ids_of(&callee.routine_id) {
            let table = cone_derived.resolve_res(id);
            out.add_write(table, record(table), by_arm);
        }
        for id in code.event_ids_of(&callee.routine_id) {
            out.events.insert(cone_derived.resolve_res(*id).to_string());
        }
        let (buffer, stored): (Vec<_>, Vec<_>) = cone_other(code.flags_of(&callee.routine_id))
            .map(str::to_string)
            .partition(fills);
        out.undecided.extend(buffer);
        out.other.extend(stored);
    }
    out
}

/// A checked run: `if Codeunit.Run(...)` or `if MyCodeunit.Run(...)` (the
/// result used), which runs the codeunit in its OWN transaction. The one
/// rule lives in [`crate::engine::l5::traps`] (B7: the forward error answers
/// read it too).
pub(crate) use crate::engine::l5::traps::is_checked_run;

fn is_site(n: &PCFNNode, t: &str) -> bool {
    n.operation_id.as_deref() == Some(t) || n.callsite_id.as_deref() == Some(t)
}

fn kids(v: &Option<Vec<PCFNNode>>) -> &[PCFNNode] {
    v.as_deref().unwrap_or(&[])
}

fn contains(n: &PCFNNode, t: &str) -> bool {
    is_site(n, t)
        || kids(&n.condition_leaves).iter().any(|c| contains(c, t))
        || kids(&n.children).iter().any(|c| contains(c, t))
        || kids(&n.else_children).iter().any(|c| contains(c, t))
}

/// Every site in `n`'s subtree.
fn collect(n: &PCFNNode, out: &mut BTreeSet<String>) {
    for id in [&n.operation_id, &n.callsite_id].into_iter().flatten() {
        out.insert(id.clone());
    }
    for c in kids(&n.condition_leaves)
        .iter()
        .chain(kids(&n.children))
        .chain(kids(&n.else_children))
    {
        collect(c, out);
    }
}

/// Every site in `n`'s subtree that can run and then fall through: an `if`
/// arm (or a `case` branch) that always exits or raises never reaches what
/// follows, so its sites are not before it.
fn collect_reaching(n: &PCFNNode, via: Via, out: &mut BTreeSet<String>) {
    for id in [&n.operation_id, &n.callsite_id].into_iter().flatten() {
        out.insert(id.clone());
    }
    for c in kids(&n.condition_leaves) {
        collect_reaching(c, via, out);
    }
    let inner = within(n, via);
    for c in kids(&n.children).iter().chain(kids(&n.else_children)) {
        match n.kind.as_str() {
            // ENG-831: of an arm, only what may run on a run out of it that `via` admits
            // (up to its last `continue`, or `break` too, as `via` says).
            "if" | "case-branch" => {
                for s in reaching_stmts(c, via).unwrap_or_default() {
                    collect_reaching(s, via, out);
                }
            }
            _ => collect_reaching(c, inner, out),
        }
    }
}

/// ENG-831: the [`Via`] for the statements of `n`'s body: `Any` in a loop's (an arm
/// there leaves that loop, which does not hold the target), else `via`.
fn within(n: &PCFNNode, via: Via) -> Via {
    match n.kind.as_str() {
        "while" | "for" | "foreach" | "repeat" => Via::Any,
        _ => via,
    }
}

/// The statements of `if`/`case` arm `arm` (an `if` arm's block, or a `case` branch)
/// that may run before the target on a run `via` admits ([`reaching_in`], ENG-831);
/// `None` when no such run exists.
fn reaching_arm(arm: &[PCFNNode], via: Via) -> Option<Vec<&PCFNNode>> {
    match arm {
        [b] if b.kind == "case-branch" => reaching_arm(kids(&b.children), via),
        _ => reaching_in(arm, via),
    }
}

/// The ids [`is_commit`] reads in `r`: its `Commit()` operations and its
/// `IsInWriteTransaction()` calls.
fn commit_ids(r: &ModelRoutine) -> BTreeSet<&str> {
    let ops = r.operation_sites.iter().filter(|o| o.kind == "commit");
    let queries = r.call_sites.iter().filter(|c| c.write_txn_query);
    ops.map(|o| o.id.as_str())
        .chain(queries.map(|c| c.id.as_str()))
        .collect()
}

/// ENG-1095: the `Commit()` operations of `r`, and the `IsInWriteTransaction()` calls that guard
/// one ([`is_guarded_commit`]); a call that only asks ends nothing.
pub(crate) fn commit_sites(r: &ModelRoutine) -> BTreeSet<&str> {
    fn guards<'a>(n: &'a PCFNNode, commits: &BTreeSet<&str>, out: &mut BTreeSet<&'a str>) {
        if is_guarded_commit(n, commits) {
            out.extend(
                kids(&n.condition_leaves)
                    .iter()
                    .filter_map(|l| l.callsite_id.as_deref()),
            );
        }
        for c in kids(&n.children).iter().chain(kids(&n.else_children)) {
            guards(c, commits, out);
        }
    }
    let ops = r.operation_sites.iter().filter(|o| o.kind == "commit");
    let mut out: BTreeSet<&str> = ops.map(|o| o.id.as_str()).collect();
    if let Some(tree) = &r.statement_tree {
        guards(tree, &commit_ids(r), &mut out);
    }
    out
}

/// ENG-942: whether a `Commit()` of `r` surely ends what its sites `writes` wrote, on every
/// path out of it ([`committed_on_return`]).
pub(crate) fn commits_last(r: &ModelRoutine, writes: &BTreeSet<&str>) -> bool {
    committed_on_return(r, false, writes, &BTreeSet::new())
}

/// ENG-427: the calls that are statements of `r`'s outer block, the ones that may be `ending` in
/// [`committed_on_return`].
pub(crate) fn outer_calls(r: &ModelRoutine) -> BTreeSet<&str> {
    fn add<'a>(n: &'a PCFNNode, out: &mut BTreeSet<&'a str>) {
        match n.kind.as_str() {
            "block" => kids(&n.children).iter().for_each(|c| add(c, out)),
            "call" => out.extend(n.callsite_id.as_deref()),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    if let Some(tree) = &r.statement_tree {
        add(tree, &mut out);
    }
    out
}

/// ENG-942, ENG-427: whether a `Commit()` surely ends, on every path out of `r`, what its sites
/// `writes` wrote and, with `was`, what was pending when `r` was entered. Reads the statements of
/// its outer block only: a commit in a branch or a loop proves nothing, nor does one that an
/// `exit` after a write may skip. The calls `ending` end the transaction too.
pub(crate) fn committed_on_return(
    r: &ModelRoutine,
    was: bool,
    writes: &BTreeSet<&str>,
    ending: &BTreeSet<&str>,
) -> bool {
    fn holds(n: &PCFNNode, ids: &BTreeSet<&str>) -> bool {
        [&n.operation_id, &n.callsite_id]
            .into_iter()
            .flatten()
            .any(|id| ids.contains(id.as_str()))
            || kids(&n.condition_leaves)
                .iter()
                .chain(kids(&n.children))
                .chain(kids(&n.else_children))
                .any(|c| holds(c, ids))
    }
    /// `None`: a path leaves with a write pending. Else whether one is pending after `n`.
    fn pending(
        n: &PCFNNode,
        was: bool,
        writes: &BTreeSet<&str>,
        commits: &BTreeSet<&str>,
        ending: &BTreeSet<&str>,
    ) -> Option<bool> {
        if n.kind == "block" {
            return kids(&n.children)
                .iter()
                .try_fold(was, |p, c| pending(c, p, writes, commits, ending));
        }
        if is_commit(n, commits) || is_one_of(n, ending) {
            return Some(false);
        }
        let now = was || holds(n, writes);
        (!now || !crate::program::body::control_flow::may_exit(n)).then_some(now)
    }
    let commits = commit_ids(r);
    // ENG-78: nobody knows where an arm that is not read writes.
    let tree = r
        .statement_tree
        .as_ref()
        .filter(|_| r.varying_line.is_none());
    tree.is_some_and(|t| {
        // A write the tree does not hold has no known place. That test reads the tree once per
        // write, so it goes last. No write needs no commit.
        !was && writes.is_empty()
            || !(commits.is_empty() && ending.is_empty())
                && pending(t, was, writes, &commits, ending) == Some(false)
                && writes.iter().all(|w| holds(t, &BTreeSet::from([*w])))
    })
}

/// ENG-1125: whether one of `r`'s sites `writes` may still be open where `r` returns with a literal
/// `exit(true)`, on some way through its statements. `r` commits nothing (the caller asks that).
pub(crate) fn open_at_exit_true(r: &ModelRoutine, writes: &BTreeSet<&str>) -> bool {
    struct Read<'x> {
        writes: &'x BTreeSet<&'x str>,
        found: bool,
    }
    /// Whether a write may be open after `nodes`, `None` when nothing runs after them.
    fn list(nodes: &[PCFNNode], open: bool, cx: &mut Read<'_>) -> Option<bool> {
        nodes.iter().try_fold(open, |open, n| node(n, open, cx))
    }
    fn node(n: &PCFNNode, open: bool, cx: &mut Read<'_>) -> Option<bool> {
        use crate::program::body::features::PathHint;
        let ids = [&n.operation_id, &n.callsite_id].into_iter().flatten();
        let mut open = open | ids.into_iter().any(|id| cx.writes.contains(id.as_str()));
        open = list(kids(&n.condition_leaves), open, cx)?;
        let body = kids(&n.children);
        let other = kids(&n.else_children);
        match n.kind.as_str() {
            "exit" => {
                cx.found |= open && n.path_hint() == Some(PathHint::Exit(true));
                None
            }
            "error" => None,
            "if" => match (list(body, open, cx), list(other, open, cx)) {
                (None, None) => None,
                (a, b) => Some(a == Some(true) || b == Some(true)),
            },
            // Without an `else` a run may take no branch.
            "case" => {
                let any = body.iter().any(PCFNNode::is_case_else);
                let ends: Vec<_> = body.iter().map(|b| node(b, open, cx)).collect();
                let ways = ends.into_iter().flatten().chain((!any).then_some(open));
                ways.reduce(|a, b| a | b)
            }
            "for" | "foreach" | "while" | "repeat" => {
                // The second time with what the first pass left open.
                let once = list(body, open, cx).unwrap_or(false);
                let again = list(body, open | once, cx).unwrap_or(false);
                Some(open | once | again)
            }
            _ => list(body, open, cx).and_then(|open| list(other, open, cx)),
        }
    }
    let mut cx = Read {
        writes,
        found: false,
    };
    if let Some(tree) = &r.statement_tree {
        node(tree, false, &mut cx);
    }
    cx.found
}

/// ENG-942: whether a `Commit()` surely runs after site `t` in each pass of the innermost loop
/// that holds it: one that no `break` or `continue` after `t` may skip.
pub(crate) fn commits_later_in_pass(r: &ModelRoutine, t: &str) -> bool {
    fn may_skip(n: &PCFNNode) -> bool {
        matches!(n.kind.as_str(), "break" | "continue")
            || kids(&n.children)
                .iter()
                .chain(kids(&n.else_children))
                .any(may_skip)
    }
    /// `outer`: the answer for what follows `nodes` in the same pass.
    fn find(nodes: &[PCFNNode], t: &str, outer: bool, commits: &BTreeSet<&str>) -> bool {
        let Some(k) = nodes.iter().position(|n| contains(n, t)) else {
            return false;
        };
        let n = &nodes[k];
        let ending = nodes[k + 1..]
            .iter()
            .find(|n| is_commit(n, commits) || may_skip(n));
        let later = ending.map_or(outer, |n| is_commit(n, commits));
        if is_site(n, t) {
            return later;
        }
        let in_header = kids(&n.condition_leaves).iter().any(|l| contains(l, t));
        // ENG-1078: the header of a `for`/`foreach` runs once, and a `break` in its body ends
        // only that loop.
        if in_header && matches!(n.kind.as_str(), "for" | "foreach") {
            return later;
        }
        // An inner loop runs `t` again before what follows that loop.
        let later = later && within(n, Via::Falls) == Via::Falls;
        if in_header {
            return later && !may_skip(n);
        }
        find(kids(&n.children), t, later, commits)
            || find(kids(&n.else_children), t, later, commits)
    }
    r.statement_tree
        .as_ref()
        .is_some_and(|tree| find(std::slice::from_ref(tree), t, false, &commit_ids(r)))
}

/// Whether statement `n` is one of the calls `ids`. (Its arguments ran before the call.)
fn is_one_of(n: &PCFNNode, ids: &BTreeSet<&str>) -> bool {
    n.kind == "call" && n.callsite_id.as_deref().is_some_and(|id| ids.contains(id))
}

/// Whether `n` is a statement that always commits: a `Commit()` leaf.
fn is_commit(n: &PCFNNode, commits: &BTreeSet<&str>) -> bool {
    n.operation_id
        .as_deref()
        .is_some_and(|id| commits.contains(id))
        || is_guarded_commit(n, commits)
}

/// ENG-22: `if IsInWriteTransaction() then Commit();` ends the open write
/// transaction on both paths: when the platform method is false nothing is
/// pending, otherwise the `Commit()` ends it (measured on BC 28:
/// `IsInWriteTransaction()` is true exactly when a checked run fails). Only
/// that shape: the whole condition is the call, not negated (`path_hint`),
/// the call is the platform's (its id is in `commits`, put there by
/// [`sites_before_where`] from `PCallSite::write_txn_query`), there is no
/// `else`, and the `then` branch is one `Commit()` statement. Any other
/// branch commit (`if X then Commit()`) ends nothing, as before.
fn is_guarded_commit(n: &PCFNNode, commits: &BTreeSet<&str>) -> bool {
    use crate::program::body::features::PathHint;
    if n.kind != "if"
        || n.path_hint() != Some(PathHint::CondCall { negated: false })
        || !kids(&n.else_children).is_empty()
    {
        return false;
    }
    let [leaf] = kids(&n.condition_leaves) else {
        return false;
    };
    if !leaf
        .callsite_id
        .as_deref()
        .is_some_and(|c| commits.contains(c))
    {
        return false;
    }
    let mut then = kids(&n.children);
    while let [only] = then {
        if only.kind == "block" {
            then = kids(&only.children);
        } else {
            break;
        }
    }
    matches!(then, [stmt] if stmt.operation_id.as_deref().is_some_and(|id| commits.contains(id)))
}

/// ENG-480: whether `r` makes a literal `Consistent(false)` call (a mark site,
/// [`crate::record_ops::record_consistent_site`]).
pub(crate) fn has_mark_site(r: &ModelRoutine) -> bool {
    r.call_sites
        .iter()
        .any(|c| c.consistent() == Some(crate::record_ops::ConsistentSite::Mark))
}

/// ENG-480: the record variable a `Consistent` call of `r` is made on, folded: the member
/// receiver, or the implicit `Rec` of a bare call.
fn consistent_receiver(r: &ModelRoutine, c: &crate::program::body::features::PCallSite) -> String {
    match &c.callee {
        crate::program::body::features::PCallee::Member { receiver, .. } => {
            let key = al_syntax::fold_identifier(
                crate::record_ops::receiver_key_text(receiver).trim_matches('"'),
            );
            // `receiver_key_text` makes `this.G` and `G` one key, which holds only where no
            // record variable of `r` shadows the global `G`: then `r.record_variables` holds the
            // global's row (`{object}/grv/{name}`, kept only when unshadowed). Otherwise
            // `this.G` gets a key no name can spell (a quoted name holds no `"`), so neither a
            // shadowing local `G` (Fable r1 P2-3) nor a local named `"this.G"` (sol r1 P1-2)
            // clears its mark.
            let bare = receiver.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
            let via_this = bare
                .get(..5)
                .is_some_and(|p| p.eq_ignore_ascii_case("this."));
            let unshadowed = || {
                r.record_variables
                    .iter()
                    .any(|v| v.id.contains("/grv/") && al_syntax::fold_identifier(&v.name) == key)
            };
            if via_this && !unshadowed() {
                format!("this.\"{key}\"")
            } else {
                key
            }
        }
        _ => "rec".to_string(),
    }
}

/// ENG-480: whether a consistency mark `r` sets may still be open when control reaches site
/// `at` (`None`: when `r` returns). Measured on BC 28.4 (probe/RESULTS.md): only
/// `Consistent(true)` on the SAME variable clears a mark (rows B, C). Read off the control-flow
/// tree as a `Commit()` is read ([`walk_list`]): a mark site of variable V is open at `at` when
/// it may run before `at` and no clear of V (nor, with `commits_end`, a `Commit()` statement,
/// which ends the transaction) is an earlier statement of a block on the way, after it. So a
/// clear in a branch or in a loop that does not hold `at` clears nothing, and a loop where each
/// may run before the other keeps the mark open. A guarded commit
/// (`if IsInWriteTransaction() then Commit()`) does not run with only a mark set (row N), so it
/// ends nothing here. With no tree, a site the tree does not hold, or (at the end) a routine
/// that may `exit` early, any mark site counts.
pub(crate) fn mark_open_at(r: &ModelRoutine, at: Option<&str>, commits_end: bool) -> bool {
    use crate::record_ops::ConsistentSite;
    if !has_mark_site(r) {
        return false;
    }
    let Some(tree) = &r.statement_tree else {
        return true;
    };
    if at.is_none() && crate::program::body::control_flow::may_exit(tree) {
        return true;
    }
    let mut vars: std::collections::BTreeMap<String, (BTreeSet<&str>, BTreeSet<&str>)> =
        std::collections::BTreeMap::new();
    for c in &r.call_sites {
        let Some(kind) = c.consistent() else { continue };
        let (marks, clears) = vars.entry(consistent_receiver(r, c)).or_default();
        match kind {
            ConsistentSite::Mark => marks.insert(c.id.as_str()),
            ConsistentSite::Clear => clears.insert(c.id.as_str()),
        };
    }
    let commits: BTreeSet<&str> = r
        .operation_sites
        .iter()
        .filter(|o| commits_end && o.kind == "commit")
        .map(|o| o.id.as_str())
        .collect();
    let at = at.map(statement_site);
    vars.values()
        .filter(|(marks, _)| !marks.is_empty())
        .any(|(marks, clears)| {
            let ends = |n: &PCFNNode| {
                n.operation_id
                    .as_deref()
                    .is_some_and(|id| commits.contains(id))
                    || n.callsite_id
                        .as_deref()
                        .is_some_and(|id| clears.contains(id))
            };
            let ends = Ends {
                ends: &ends,
                blocks: true,
            };
            let mut out = BTreeSet::new();
            match at {
                Some(t) => {
                    let tree: &[PCFNNode] = std::slice::from_ref(tree);
                    if !walk_list_by(tree, t, ends, &mut out, &mut false, &mut May::none()) {
                        return true;
                    }
                }
                None => walk_to_end(std::slice::from_ref(tree), ends, &mut out),
            }
            marks.iter().any(|m| out.contains(*m))
        })
}

/// ENG-480: the sites of `nodes` that may run before the end of the list, restarting after each
/// statement `ends` says ends what ran before it (a block's statements run in order).
fn walk_to_end(nodes: &[PCFNNode], ends: Ends<'_>, out: &mut BTreeSet<String>) {
    for n in nodes {
        if (ends.ends)(n) {
            out.clear();
        } else if n.kind == "block" && n.condition_leaves.is_none() {
            walk_to_end(kids(&n.children), ends, out);
        } else {
            collect_reaching(n, Via::Falls, out);
        }
    }
}

/// Add to `out` the sites that may run before `t` in the statement list
/// `nodes`; `false` when `t` is not in it. A `Commit()` statement on the way
/// ends the earlier transaction: everything collected so far (including what
/// the enclosing levels added) is committed, so `out` restarts after it, and
/// `cleared` is set. ENG-382: `may` tracks the may-clears ([`May::add`]); a
/// `Commit()` ends what they opened too.
fn walk_list(
    nodes: &[PCFNNode],
    t: &str,
    commits: &BTreeSet<&str>,
    out: &mut BTreeSet<String>,
    cleared: &mut bool,
    may: &mut May<'_>,
) -> bool {
    let ends = |n: &PCFNNode| is_commit(n, commits);
    let ends = Ends {
        ends: &ends,
        blocks: false,
    };
    walk_list_by(nodes, t, ends, out, cleared, may)
}

/// [`walk_list`], where `ends.ends(n)` says whether statement `n` ends what ran before it (a
/// `Commit()`; ENG-480: also a clear of a consistency mark, [`mark_open_at`]).
#[derive(Clone, Copy)]
struct Ends<'e> {
    ends: &'e dyn Fn(&PCFNNode) -> bool,
    /// ENG-480 (sol r1 P1-4): read the statements of an earlier plain `begin ... end` block in
    /// order, so an ending statement inside it counts. Marks only: for a `Commit()` it would
    /// move master's pending-write findings (ENG-554).
    blocks: bool,
}

fn walk_list_by(
    nodes: &[PCFNNode],
    t: &str,
    ends: Ends<'_>,
    out: &mut BTreeSet<String>,
    cleared: &mut bool,
    may: &mut May<'_>,
) -> bool {
    let Some(k) = nodes.iter().position(|n| contains(n, t)) else {
        return false;
    };
    for n in &nodes[..k] {
        if (ends.ends)(n) {
            out.clear();
            *cleared = true;
            may.open.clear();
            may.cleared = false;
            continue;
        }
        // Marks only (`blocks`): their walks carry no may-clears.
        if ends.blocks && n.kind == "block" && n.condition_leaves.is_none() {
            walk_to_end(kids(&n.children), ends, out);
            continue;
        }
        may.add(n, out);
    }
    walk_node(&nodes[k], t, ends, out, cleared, may);
    true
}

/// `n` holds `t`: add what runs before `t` inside `n`.
fn walk_node(
    n: &PCFNNode,
    t: &str,
    commits: Ends<'_>,
    out: &mut BTreeSet<String>,
    cleared: &mut bool,
    may: &mut May<'_>,
) {
    let leaves = kids(&n.condition_leaves);
    if walk_list_by(leaves, t, commits, out, cleared, may) {
        // `t` is in the condition (or the arguments). A `while` condition
        // runs again after each pass of the body, and a `repeat` condition
        // after the body of the same pass: the body may run before `t`
        // (ENG-22 review). A `for` range is evaluated once, before the body.
        // An earlier pass also ran the whole condition (round 2): `t` itself
        // and the operands after it (`while Worker() do;`).
        if matches!(n.kind.as_str(), "while" | "repeat") {
            // ENG-831: the body reaches the condition by falling through or `continue`.
            let via = std::mem::replace(&mut may.via, Via::Continue);
            for c in kids(&n.children)
                .iter()
                .chain(kids(&n.else_children))
                .chain(leaves)
            {
                may.add(c, out);
            }
            may.via = via;
        }
        return;
    }
    // A condition (or a call's arguments) runs before the body (or the call); a `repeat`
    // condition only after it (below).
    let repeat = n.kind == "repeat";
    if !repeat {
        for l in leaves {
            may.add(l, out);
        }
    }
    if is_site(n, t) {
        return;
    }
    match n.kind.as_str() {
        // An earlier iteration ran the whole body. Then this iteration runs
        // the body's statements before the one that holds `t`: a `Commit()`
        // among them ends everything before it, earlier iterations included
        // (B7 review: CDO's `SendQueue` commits before its checked
        // `Codeunit.Run` inside a `repeat` loop).
        "for" | "foreach" | "while" | "repeat" => {
            // sol r2 P1: the first pass of a `repeat` runs nothing of the loop before `t`.
            let first = repeat.then(|| (may.open.clone(), may.cleared, out.clone()));
            // ENG-831: an earlier pass reaches this one by falling through or `continue`,
            // never by `break`.
            let via = std::mem::replace(&mut may.via, Via::Continue);
            for c in kids(&n.children).iter().chain(kids(&n.else_children)) {
                may.add(c, out);
            }
            may.via = via;
            // ENG-382 (sol rebase review P1a): a `while` or `repeat` condition runs again
            // after that pass, before this one, so a may-clear there opens the pass's writes.
            // (With no may-clear its sites are already in `out`: no change.)
            if matches!(n.kind.as_str(), "while" | "repeat") {
                for l in leaves {
                    may.add(l, out);
                }
            }
            // A `repeat`: the first pass or a later one, as two arms ([`May::paths`]): a site
            // is firm when either leaves it pending.
            if let Some((open0, cleared0, out0)) = first {
                let firm: BTreeSet<String> = out
                    .difference(&may.open)
                    .chain(out0.difference(&open0))
                    .cloned()
                    .collect();
                may.open = out.difference(&firm).cloned().collect();
                may.cleared &= cleared0;
            }
            if !walk_list_by(kids(&n.children), t, commits, out, cleared, may) {
                walk_list_by(kids(&n.else_children), t, commits, out, cleared, may);
            }
        }
        // A `case` runs ONE branch: only the one that holds `t`.
        "case" => {
            if let Some(b) = kids(&n.children).iter().find(|b| contains(b, t)) {
                walk_node(b, t, commits, out, cleared, may);
            }
        }
        // Only the branch that holds `t` runs before it.
        _ => {
            if !walk_list_by(kids(&n.children), t, commits, out, cleared, may) {
                walk_list_by(kids(&n.else_children), t, commits, out, cleared, may);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: &str) -> PCFNNode {
        PCFNNode {
            kind: kind.to_string(),
            operation_id: None,
            callsite_id: None,
            condition_guard: None,
            condition_leaves: None,
            children: None,
            else_children: None,
            rare: None,
            source_range: None,
            flow: None,
        }
    }

    fn op(id: &str) -> PCFNNode {
        let mut n = node("op");
        n.operation_id = Some(id.to_string());
        n
    }

    fn with(kind: &str, children: Vec<PCFNNode>, else_children: Option<Vec<PCFNNode>>) -> PCFNNode {
        let mut n = node(kind);
        n.children = Some(children);
        n.else_children = else_children;
        n
    }

    fn before(tree: &PCFNNode, t: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        assert!(walk_list(
            std::slice::from_ref(tree),
            t,
            &BTreeSet::new(),
            &mut out,
            &mut false,
            &mut no_may()
        ));
        out.into_iter().collect()
    }

    /// ENG-852: an operation that stands at a call site (on a call's result, a `FieldRef`, a media
    /// import, a page's save, an import's row) repeats where a loop holds that site. A neighbour
    /// whose id only starts the same (`r/cs1`, `r/cs12`) is another place.
    #[test]
    fn an_operation_at_a_call_site_repeats_with_that_site_only() {
        let call = |id: &str| {
            let mut n = node("call");
            n.callsite_id = Some(id.to_string());
            n
        };
        let mut r = crate::engine::l5::test_support::routine("r", "procedure");
        r.statement_tree = Some(std::sync::Arc::new(with(
            "block",
            vec![
                with("while", vec![call("r/cs12")], None),
                call("r/cs1"),
                with("while", vec![call("r/cs2")], None),
            ],
            None,
        )));
        let mut wrong = Vec::new();
        for op in [
            "",
            "/callresult",
            "/fieldref",
            "/media",
            "/pagesave",
            "/dataset0",
        ] {
            for (site, want) in [("r/cs1", false), ("r/cs12", true), ("r/cs2", true)] {
                let b = sites_before(&r, &[&format!("{site}{op}")], false);
                if b.all || b.repeats != want {
                    wrong.push(format!("{site}{op}: {}", b.repeats));
                }
            }
        }
        assert!(wrong.is_empty(), "wrong: {wrong:?}");
    }

    /// `a; if c then (b; T) else e; z` -> before T: a, b (not e, not z, not T).
    /// `while: (w; T)` -> before T: w and T itself (an earlier iteration).
    #[test]
    fn may_before_follows_order_branches_and_loops() {
        let tree = with(
            "block",
            vec![
                op("a"),
                with(
                    "if",
                    vec![with("block", vec![op("b"), op("T")], None)],
                    Some(vec![op("e")]),
                ),
                op("z"),
            ],
            None,
        );
        assert_eq!(before(&tree, "T"), vec!["a", "b"]);
        let looped = with(
            "block",
            vec![with("while", vec![op("w"), op("T")], None), op("z")],
            None,
        );
        assert_eq!(before(&looped, "T"), vec!["T", "w"]);
    }

    /// A loop of kind `lp` around `stmt`, in the builder's shape: a `repeat` body is flat,
    /// a `while`/`for`/`foreach` body one block.
    fn looped(lp: &str, stmt: PCFNNode) -> PCFNNode {
        let body = if lp == "repeat" {
            stmt
        } else {
            with("block", vec![stmt], None)
        };
        with(lp, vec![body], None)
    }

    /// `(sites before T, open, may-cleared)` with `U` the routine's one may-clear when `may`.
    fn before_all(tree: &PCFNNode, t: &str, may: bool) -> (Vec<String>, Vec<String>, bool) {
        let ids: BTreeSet<&str> = ["U"].into_iter().collect();
        let mut m = May {
            ids: if may { &ids } else { &NONE },
            open: BTreeSet::new(),
            cleared: false,
            via: Via::Falls,
        };
        let mut out = BTreeSet::new();
        let tree = std::slice::from_ref(tree);
        assert!(walk_list(
            tree,
            t,
            &BTreeSet::new(),
            &mut out,
            &mut false,
            &mut m
        ));
        (
            out.into_iter().collect(),
            m.open.into_iter().collect(),
            m.cleared,
        )
    }

    /// ENG-831: `<loop>: <arm: g; if c then break|continue; U; d; Error>` then `T`, the arm an
    /// `if` arm or a `case` branch. It does not always raise (it may leave the loop first), so
    /// `g` runs before `T`; `U` and `d` run only on the way to the raise, so `d` is not before
    /// `T` and the may-clear `U` clears nothing (sol r1 P1): `g` stays firm. Through
    /// `collect_reaching` (no may-clear: the loop's sites) and `May::paths` (with one).
    /// Breaks: `reaching_stmts` ignores `leaves_loop` -> `g` missing; the whole arm walked ->
    /// `d` before `T`, `g` open, cleared; a loop's body walked at the outer `Via` (`within`)
    /// -> `g` missing; nested blocks kept whole (`flat`) -> the nested case: `d`, cleared; a
    /// `while` body opened by a may-clear anywhere in it (`holds`) -> `g` open there.
    #[test]
    fn an_arm_that_may_leave_its_loop_before_it_raises_reaches_what_follows() {
        let b = |v: Vec<PCFNNode>| with("block", v, None);
        for leave in ["break", "continue"] {
            // sol r2 P1: also as `g; begin if c then leave; U; d; Error end`.
            for kind in ["if", "case", "nested"] {
                for may in [false, true] {
                    let tail = vec![
                        with("if", vec![b(vec![node(leave)])], None),
                        op("U"),
                        op("d"),
                        node("error"),
                    ];
                    let arm = if kind == "nested" {
                        b(vec![op("g"), b(tail)])
                    } else {
                        b([vec![op("g")], tail].concat())
                    };
                    let stmt = if kind != "case" {
                        with("if", vec![arm], None)
                    } else {
                        with("case", vec![with("case-branch", vec![arm], None)], None)
                    };
                    for lp in ["repeat", "while"] {
                        let tree = b(vec![looped(lp, stmt.clone()), op("T")]);
                        let (sites, open, cleared) = before_all(&tree, "T", may);
                        let what = format!("{leave} {kind} {lp} {may}: {sites:?} {open:?}");
                        assert!(sites.contains(&"g".to_string()), "{what}");
                        assert!(!sites.contains(&"d".to_string()), "{what}");
                        assert!(open.is_empty() && !cleared, "{what}");
                    }
                }
            }
        }
    }

    /// ENG-831 (for ENG-830's d9 coverage): `<loop>: if b then (T; if c then continue|break;
    /// Error)`: with `continue`, an earlier pass ran `T` and went on, so `T` is in the walk's
    /// output, which [`Before::repeats`] reads, in every loop kind, with or
    /// without a may-clear; with `break`, the pass that ran `T` ended the loop, so it is not
    /// (sol r2 P2: master's answer). Breaks: `reaching_stmts` ignores `leaves_loop` -> `T`
    /// missing on `continue`; the earlier passes walked at `Via::Any` -> `T` there on `break`.
    #[test]
    fn a_target_in_an_arm_that_continues_before_it_raises_repeats_in_every_loop() {
        let b = |v: Vec<PCFNNode>| with("block", v, None);
        for leave in ["continue", "break"] {
            for lp in ["while", "for", "foreach", "repeat"] {
                for may in [false, true] {
                    let mut arm = vec![op("T")];
                    if may {
                        arm.push(op("U"));
                    }
                    arm.push(with("if", vec![b(vec![node(leave)])], None));
                    arm.push(node("error"));
                    let tree = b(vec![looped(lp, with("if", vec![b(arm)], None))]);
                    let (sites, _, _) = before_all(&tree, "T", may);
                    let again = sites.contains(&"T".to_string());
                    assert_eq!(again, leave == "continue", "{leave} {lp} {may}: {sites:?}");
                }
            }
        }
    }

    /// ENG-831 (Opus r2 P1-1, sol r2 P1): `<loop>: (if b then (g; if c then break|continue; U;
    /// d; Error)); T`, `T` later in the same pass. A run through the arm reaches `T` only on a
    /// later pass, after a `continue`: so `g` is before `T` on `continue` and not on `break`
    /// (master's answer), `d` never, and the may-clear `U` clears nothing, in every loop kind.
    /// The same with `T` in a `while`/`repeat` condition. Breaks: the current pass walked at
    /// `Via::Any` -> `g` before `T` on `break`; the condition walk at `Via::Falls` -> `g`
    /// missing there on `continue`.
    #[test]
    fn an_arm_that_breaks_before_it_raises_does_not_reach_the_rest_of_its_pass() {
        let b = |v: Vec<PCFNNode>| with("block", v, None);
        for leave in ["continue", "break"] {
            for lp in ["while", "for", "foreach", "repeat"] {
                for may in [false, true] {
                    let arm = b(vec![
                        op("g"),
                        with("if", vec![b(vec![node(leave)])], None),
                        op("U"),
                        op("d"),
                        node("error"),
                    ]);
                    let body = vec![with("if", vec![arm.clone()], None), op("T")];
                    let body = if lp == "repeat" { body } else { vec![b(body)] };
                    let tree = b(vec![with(lp, body, None)]);
                    // Opus r3: with `T` in a `while`/`repeat` condition, the body reaches it
                    // the same way (the condition walk).
                    let mut cond = with(lp, vec![b(vec![with("if", vec![arm], None)])], None);
                    cond.condition_leaves = Some(vec![op("T")]);
                    let trees = if matches!(lp, "while" | "repeat") {
                        vec![("body", tree), ("condition", b(vec![cond]))]
                    } else {
                        vec![("body", tree)]
                    };
                    for (at, tree) in trees {
                        let (sites, open, cleared) = before_all(&tree, "T", may);
                        let what = format!("{leave} {lp} {at} {may}: {sites:?} {open:?}");
                        let g = sites.contains(&"g".to_string());
                        assert_eq!(g, leave == "continue", "{what}");
                        assert!(!sites.contains(&"d".to_string()), "{what}");
                        assert!(open.is_empty() && !cleared, "{what}");
                    }
                }
            }
        }
    }

    /// `(sites before T, cleared)` with `C` the routine's one Commit.
    fn before_committed(tree: &PCFNNode, t: &str) -> (Vec<String>, bool) {
        let mut out = BTreeSet::new();
        let mut cleared = false;
        let commits: BTreeSet<&str> = ["C"].into_iter().collect();
        assert!(walk_list(
            std::slice::from_ref(tree),
            t,
            &commits,
            &mut out,
            &mut cleared,
            &mut no_may()
        ));
        (out.into_iter().collect(), cleared)
    }

    static NONE: std::sync::LazyLock<BTreeSet<&'static str>> =
        std::sync::LazyLock::new(BTreeSet::new);

    fn no_may() -> May<'static> {
        May {
            ids: &NONE,
            open: BTreeSet::new(),
            cleared: false,
            via: Via::Falls,
        }
    }

    /// `(open sites before T, may-cleared)` with `U` the routine's one may-clear and `C` its
    /// one Commit.
    fn before_may(tree: &PCFNNode, t: &str) -> (Vec<String>, bool) {
        let ids: BTreeSet<&str> = ["U"].into_iter().collect();
        let commits: BTreeSet<&str> = ["C"].into_iter().collect();
        let mut m = May {
            ids: &ids,
            open: BTreeSet::new(),
            cleared: false,
            via: Via::Falls,
        };
        let mut out = BTreeSet::new();
        assert!(walk_list(
            std::slice::from_ref(tree),
            t,
            &commits,
            &mut out,
            &mut false,
            &mut m
        ));
        (m.open.into_iter().collect(), m.cleared)
    }

    /// ENG-382: a may-clear on the way opens what ran before it; one in a branch opens only
    /// its own statement's sites; a write after it, also in a later loop pass, stays firm; a
    /// Commit after it ends it.
    #[test]
    fn a_may_clear_opens_what_ran_before_it() {
        let b = |v: Vec<PCFNNode>| with("block", v, None);
        // The may-clear's own call is open too (step 5): its cone may write before its unknown code.
        assert_eq!(
            before_may(&b(vec![op("w"), op("U"), op("x"), op("T")]), "T"),
            (vec!["U".to_string(), "w".to_string()], true)
        );
        // In a branch: `w` stays firm, the branch's own sites are open, nothing is cleared.
        let branch = b(vec![
            op("w"),
            with("if", vec![b(vec![op("v"), op("U")])], None),
            op("T"),
        ]);
        let (open, cleared) = before_may(&branch, "T");
        assert!(!cleared && open.contains(&"v".to_string()) && !open.contains(&"w".to_string()));
        // A loop around T: the earlier pass's `w` is open, this pass's `w` (after U) is firm.
        let after = b(vec![with("while", vec![op("U"), op("w"), op("T")], None)]);
        let (open, cleared) = before_may(&after, "T");
        assert!(cleared && !open.contains(&"w".to_string()), "{open:?}");
        let before = b(vec![with("while", vec![op("w"), op("U"), op("T")], None)]);
        assert!(before_may(&before, "T").0.contains(&"w".to_string()));
        // A Commit after the may-clear ends it.
        assert_eq!(
            before_may(&b(vec![op("w"), op("U"), op("C"), op("T")]), "T"),
            (vec![], false)
        );
    }

    /// ENG-382 (sol rebase review P1a): `while U do (T; w)` and `repeat (T; w) until U`: the
    /// earlier pass's `w` ran before the condition that leads to this pass, so it is open.
    /// DISCRIMINATION: drop the condition's second `may.add` in `walk_node`'s loop arm → `w`
    /// stays firm; this fails.
    #[test]
    fn a_loop_condition_after_the_earlier_pass_opens_its_writes() {
        // `a` runs before the loop. A `while` condition runs before the first pass too: `a` is
        // open and the may-clear runs on every path. A `repeat` condition runs only after a
        // pass (sol r2 P1): on the first pass `a` is pending, firm, and nothing cleared.
        for (kind, first_pass_clears) in [("while", true), ("repeat", false)] {
            let mut l = with(
                kind,
                vec![with("block", vec![op("T"), op("w")], None)],
                None,
            );
            l.condition_leaves = Some(vec![op("U")]);
            let (open, cleared) = before_may(&with("block", vec![op("a"), l], None), "T");
            assert!(
                cleared == first_pass_clears
                    && open.contains(&"w".to_string())
                    && open.contains(&"a".to_string()) == first_pass_clears,
                "{kind}: {open:?} {cleared}"
            );
        }
    }

    /// ENG-382 review A, C, D: a may-clear inside a container that always runs (`with` /
    /// `asserterror` = `other[block]`, a nested block, the undecided-Error `block{call,
    /// case{error}}` shape, a `repeat` body) clears what ran before it; one in a `while` or
    /// `repeat` condition opens the body too; one in every arm of an exhaustive `if` / `case`
    /// clears, one in some arm does not; a write after it in its own arm stays firm.
    #[test]
    fn a_may_clear_that_surely_runs_clears_whatever_holds_it() {
        let b = |v: Vec<PCFNNode>| with("block", v, None);
        let opens_w = |tree: PCFNNode, what: &str| {
            let (open, cleared) = before_may(&b(vec![op("w"), tree, op("T")]), "T");
            assert!(
                cleared && open.contains(&"w".to_string()),
                "{what}: {open:?}"
            );
        };
        opens_w(with("other", vec![b(vec![op("U")])], None), "with");
        opens_w(b(vec![op("U")]), "nested block");
        let raise = with(
            "case",
            vec![with("case-branch", vec![b(vec![node("error")])], None)],
            None,
        );
        opens_w(b(vec![op("U"), raise]), "undecided Error");
        opens_w(with("repeat", vec![b(vec![op("U")])], None), "repeat body");
        let arms = |else_: bool| {
            with(
                "if",
                vec![b(vec![op("U")])],
                else_.then(|| vec![b(vec![op("U")])]),
            )
        };
        opens_w(arms(true), "every if arm");
        let mut otherwise = with("case-branch", vec![b(vec![op("U")])], None);
        otherwise.rare_mut().is_case_else = true;
        let case = |else_: Option<PCFNNode>| {
            let mut v = vec![with("case-branch", vec![b(vec![op("U")])], None)];
            v.extend(else_);
            with("case", v, None)
        };
        opens_w(case(Some(otherwise)), "every case arm");
        // Not every path: `w` stays firm and nothing is cleared.
        for (what, tree) in [("if, no else", arms(false)), ("case, no else", case(None))] {
            let (open, cleared) = before_may(&b(vec![op("w"), tree, op("T")]), "T");
            assert!(
                !cleared && !open.contains(&"w".to_string()),
                "{what}: {open:?}"
            );
        }
        // A condition that runs after the body opens it.
        let mut wl = with("while", vec![b(vec![op("x")])], None);
        wl.condition_leaves = Some(vec![op("U")]);
        let mut rp = with("repeat", vec![b(vec![op("x")])], None);
        rp.condition_leaves = Some(vec![op("U")]);
        for (what, tree) in [("while", wl), ("repeat", rp)] {
            let (open, cleared) = before_may(&b(vec![tree, op("T")]), "T");
            assert!(
                cleared && open.contains(&"x".to_string()),
                "{what}: {open:?}"
            );
        }
        // In an arm: a write after the may-clear in its own arm is firm.
        let (open, _) = before_may(
            &b(vec![
                with("if", vec![b(vec![op("U"), op("v")])], None),
                op("T"),
            ]),
            "T",
        );
        assert!(!open.contains(&"v".to_string()), "{open:?}");
    }

    /// A Commit statement on the way to T ends the open transaction (`cleared`)
    /// also when T is nested deeper; a Commit in a branch, in a loop, or after
    /// T does not.
    #[test]
    fn a_commit_on_the_way_clears_and_a_branch_or_loop_commit_does_not() {
        let b = |v: Vec<PCFNNode>| with("block", v, None);
        let on_the_way = b(vec![
            op("a"),
            op("C"),
            op("x"),
            with("if", vec![b(vec![op("y"), op("T")])], None),
        ]);
        assert_eq!(
            before_committed(&on_the_way, "T"),
            (vec!["x".into(), "y".into()], true)
        );
        let in_branch = b(vec![
            op("a"),
            with("if", vec![b(vec![op("C")])], None),
            op("T"),
        ]);
        assert!(!before_committed(&in_branch, "T").1);
        // A Commit in a loop on the way to T in the same iteration ends what
        // ran before, earlier iterations included (B7 review: CDO's
        // `SendQueue` commits before its checked run inside `repeat`).
        let in_loop = b(vec![
            op("a"),
            with("while", vec![op("w"), op("C"), op("T"), op("z")], None),
        ]);
        assert_eq!(before_committed(&in_loop, "T"), (vec![], true));
        // One after T in the loop body does not (the first iteration
        // reaches T before it).
        let loop_after = b(vec![
            op("a"),
            with("while", vec![op("w"), op("T"), op("C")], None),
        ]);
        let (sites, cleared) = before_committed(&loop_after, "T");
        assert!(!cleared);
        assert!(sites.contains(&"a".to_string()) && sites.contains(&"w".to_string()));
        // One in a loop that does not hold T ends nothing.
        let other_loop = b(vec![op("a"), with("while", vec![op("C")], None), op("T")]);
        assert!(!before_committed(&other_loop, "T").1);
        let after = b(vec![op("a"), op("T"), op("C")]);
        assert_eq!(before_committed(&after, "T"), (vec!["a".into()], false));
    }

    /// ENG-464 (review1 F1): "sited" and "followed" read one edge set. `dep`'s call to `inner`
    /// is a `Maybe` edge the typed cone carries (a direct call): it has a target, so `dep/cs0`
    /// is no unknown code, and only the dependency reach can follow it (a filter to `Resolved`
    /// edges would drop it). `inner` runs a call no edge resolves, so `dep`, and `ws` through
    /// it, may reach unknown code. (A `Maybe` METHOD edge in dependency code is now unknown
    /// code at its own site: the owner's guard, pinned apart.) Stated by hand.
    #[test]
    fn the_reach_follows_every_dependency_edge_that_makes_a_site_sited() {
        use crate::engine::l5::test_support::{call_site, routine};
        use crate::program::model::calls::CallEdge;
        use crate::program::model::ix::RoutineIx;
        use crate::program::model::taxonomy::{DispatchKind, Resolution};
        let mut ws = routine("ws", "procedure");
        ws.call_sites.push(call_site("ws/cs0", "Dep", vec![]));
        let mut dep = routine("dep", "procedure");
        dep.call_sites.push(call_site("dep/cs0", "Inner", vec![]));
        let mut inner = routine("inner", "procedure");
        inner
            .call_sites
            .push(call_site("inner/cs0", "Nowhere", vec![]));
        let rows = vec![ws, dep, inner];
        let edge = |ix: u32, from: &str, cs: &str, to: &str, res: Resolution| {
            let mut e = CallEdge::base(RoutineIx(ix), from, cs, "");
            e.set_one(to);
            e.dispatch_kind = DispatchKind::Method;
            e.resolution = res;
            e
        };
        let primary = [edge(0, "ws", "ws/cs0", "dep", Resolution::Resolved)];
        let mut dependency = [edge(1, "dep", "dep/cs0", "inner", Resolution::Maybe)];
        dependency[0].dispatch_kind = DispatchKind::Direct;
        let facts = UnknownFacts::of(&rows, None, &primary, &dependency);
        let sites: BTreeSet<&str> = facts.sites.iter().map(String::as_str).collect();
        assert_eq!(sites, BTreeSet::from(["inner/cs0"]), "precondition");
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.entry("ws").or_default().push((Some("ws/cs0"), "dep"));
        let u = UnknownCode::build(&facts, &fwd, &rows, &by_id);
        assert!(
            ["inner", "dep", "ws"].iter().all(|r| u.reach.contains(r)),
            "{:?}",
            u.reach
        );
    }

    /// ENG-464 (ENG-466 folded in): a dependency row with no body (a symbol-only app's) is
    /// unknown code; a cataloged platform native with no body is not (its behaviour is known,
    /// `platform_natives::pure_native`); a workspace row is never "not loaded". Stated by hand.
    #[test]
    fn a_row_with_no_body_is_unknown_code_unless_a_platform_native() {
        use crate::engine::l5::test_support::routine;
        use crate::program::model::platform_natives::SYSTEM_APP;
        let row = |id: &str, app: &str, body: bool| {
            let mut r = routine(id, "procedure");
            r.app_guid = app.to_string();
            r.body_available = body;
            r
        };
        let mut native = row("native", SYSTEM_APP, false);
        native.object_number = 2000000024;
        native.name = "ToBase64".to_string();
        // sol r2 item 3: a body the parser did not read whole is unread too, in either role.
        let partial = |id: &str, app: &str| {
            let mut r = row(id, app, true);
            r.parse_incomplete = true;
            r
        };
        let rows = vec![
            row("ws", "primary", true),
            row("sym", "dep", false),
            native,
            row("wsdecl", "primary", false),
            partial("deppart", "dep"),
            partial("wspart", "primary"),
        ];
        let facts = UnknownFacts::of(&rows, Some("primary"), &[], &[]);
        assert_eq!(
            facts.unread,
            vec![1, 4, 5],
            "the symbol-only row and the incompletely parsed bodies"
        );
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.entry("ws")
            .or_default()
            .extend([(Some("ws/cs0"), "sym"), (Some("ws/cs1"), "native")]);
        let u = UnknownCode::build(&facts, &fwd, &rows, &by_id);
        assert!(
            u.reach.contains("ws") && u.reach.contains("sym"),
            "{:?}",
            u.reach
        );
        assert!(!u.reach.contains("native"), "{:?}", u.reach);
        assert!(u.reach.contains("deppart") && u.reach.contains("wspart"));
    }

    /// A routine with one call site per (id, edges) case, and every edge of them.
    fn classify(
        cases: &[(&str, bool, Vec<crate::program::model::calls::CallEdge>)],
    ) -> BTreeSet<String> {
        use crate::engine::l5::test_support::{call_site, routine};
        let mut r = routine("r", "procedure");
        let mut edges = Vec::new();
        for (id, checked, es) in cases {
            let mut cs = call_site(id, "X.Y", vec![]);
            cs.checked_run = *checked;
            r.call_sites.push(cs);
            edges.extend(es.iter().cloned());
        }
        let rows = vec![r];
        unknown_code_sites(&rows, &edges, &[])
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    /// One edge of site `cs`: `to` its target, `res` its resolution.
    fn alt(
        cs: &str,
        to: Option<&str>,
        res: crate::program::model::taxonomy::Resolution,
    ) -> crate::program::model::calls::CallEdge {
        let mut e = crate::program::model::calls::CallEdge::base(
            crate::program::model::ix::RoutineIx(0),
            "r",
            cs,
            "",
        );
        to.into_iter().for_each(|to| e.set_one(to));
        e.resolution = res;
        // A kind the typed cone carries: a test that needs another kind sets it.
        e.dispatch_kind = crate::program::model::taxonomy::DispatchKind::Direct;
        e
    }

    /// ENG-464 (sol r2 item 2): the classification reads the WHOLE site: one unknown
    /// alternative makes it unknown code whatever known target or platform-method edge sits
    /// beside it; only sites whose every alternative is known are known. Stated by hand: the
    /// interface shape (a loaded implementation `Maybe` + one outside the model, a to-less
    /// `ExternalTarget`, `program_calls.rs`), a builtin beside an unknown edge, and dispatch
    /// metadata naming an implementation that did not resolve.
    #[test]
    fn one_unknown_alternative_makes_the_site_unknown_code() {
        use crate::program::model::taxonomy::Resolution as R;
        let mut meta_open = alt("open", Some("impl"), R::Maybe);
        meta_open.dispatch_meta = Some(crate::program::model::calls::DispatchMeta {
            interface_name: "I".into(),
            total_impls: 2,
            unresolved_impls: vec![("Codeunit".into(), "Gone".into())],
            enum_implementers: Vec::new(),
            closed_over: Vec::new(),
            publisher_scoped: false,
        });
        let got = classify(&[
            (
                "iface",
                false,
                vec![
                    alt("iface", Some("impl"), R::Maybe),
                    alt("iface", None, R::ExternalTarget),
                ],
            ),
            (
                "mixed",
                false,
                vec![
                    alt("mixed", None, R::Builtin),
                    alt("mixed", None, R::MemberNotFound),
                ],
            ),
            ("open", false, vec![meta_open]),
            ("none", false, vec![]),
            ("known", false, vec![alt("known", Some("t"), R::Resolved)]),
            (
                "knownmix",
                false,
                vec![
                    alt("knownmix", Some("t"), R::Maybe),
                    alt("knownmix", None, R::Builtin),
                ],
            ),
            ("platform", false, vec![alt("platform", None, R::Builtin)]),
        ]);
        assert_eq!(
            got,
            BTreeSet::from(["iface", "mixed", "open", "none"].map(String::from))
        );
    }

    /// ENG-464 (the guard, sol reviews 5 and 6): a targeted `Maybe` method edge (no typed edge,
    /// so no cone) makes its SITE unknown code in the dependency half only; in the workspace half
    /// the site keeps master's reading and the ROW holding it is a cone gap (seeded). A
    /// `Resolved` method edge is neither, in both halves. Stated by hand.
    #[test]
    fn an_edge_the_typed_cone_drops_is_unknown_code_or_a_cone_gap() {
        use crate::engine::l5::test_support::{call_site, routine};
        use crate::program::model::taxonomy::{DispatchKind, Resolution as R};
        let mut ws = routine("ws", "procedure");
        for id in ["ws/maybe", "ws/resolved"] {
            ws.call_sites.push(call_site(id, "T.Get", vec![]));
        }
        let mut wsk = routine("wsk", "procedure");
        wsk.call_sites
            .push(call_site("wsk/resolved", "T.Get", vec![]));
        let mut dep = routine("dep", "procedure");
        for id in ["dep/maybe", "dep/resolved"] {
            dep.call_sites.push(call_site(id, "T.Get", vec![]));
        }
        let rows = vec![ws, wsk, dep, routine("t", "procedure")];
        let method = |ix: u32, cs: &str, res: R| {
            let mut e = alt(cs, Some("t"), res);
            e.dispatch_kind = DispatchKind::Method;
            e.from_ix = crate::program::model::ix::RoutineIx(ix);
            e
        };
        let primary = [
            method(0, "ws/maybe", R::Maybe),
            method(0, "ws/resolved", R::Resolved),
            method(1, "wsk/resolved", R::Resolved),
        ];
        let dependency = [
            method(2, "dep/maybe", R::Maybe),
            method(2, "dep/resolved", R::Resolved),
        ];
        let facts = UnknownFacts::of(&rows, None, &primary, &dependency);
        let sites: BTreeSet<&str> = facts.sites.iter().map(String::as_str).collect();
        assert_eq!(sites, BTreeSet::from(["dep/maybe"]));
        assert_eq!(
            facts.cone_gaps,
            vec![0],
            "only the workspace row with the Maybe edge"
        );
    }

    /// ENG-464 (sol review6): a cone gap seeds its row, and the reach climbs to the row's
    /// callers (the wrapper's caller); the row's callees are not seeded. Stated by hand.
    #[test]
    fn a_cone_gap_seeds_its_row_for_its_callers() {
        use crate::engine::l5::test_support::routine;
        let rows = vec![
            routine("root", "procedure"),
            routine("helper", "procedure"),
            routine("get", "procedure"),
        ];
        let facts = UnknownFacts {
            cone_gaps: vec![1],
            ..Default::default()
        };
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.entry("root")
            .or_default()
            .push((Some("root/cs0"), "helper"));
        fwd.entry("helper")
            .or_default()
            .push((Some("helper/cs0"), "get"));
        let u = UnknownCode::build(&facts, &fwd, &rows, &by_id);
        let reach: BTreeSet<&str> = u.reach.iter().collect();
        assert_eq!(reach, BTreeSet::from(["helper", "root"]));
    }

    /// ENG-464 (orchestrator a): a checked run is the classification's only exception. A
    /// checked run of unknown code is no unknown-code site (its writes end with the run); the
    /// same unknown alternatives unchecked are.
    #[test]
    fn a_checked_run_of_unknown_code_is_not_unknown_code() {
        use crate::program::model::taxonomy::Resolution as R;
        let got = classify(&[
            (
                "checked",
                true,
                vec![alt(
                    "checked",
                    None,
                    R::Unknown(crate::program::model::calls::UnknownReason::BareUnresolved),
                )],
            ),
            (
                "unchecked",
                false,
                vec![alt(
                    "unchecked",
                    None,
                    R::Unknown(crate::program::model::calls::UnknownReason::BareUnresolved),
                )],
            ),
            ("checkedbare", true, vec![]),
            ("uncheckedbare", false, vec![]),
        ]);
        assert_eq!(
            got,
            BTreeSet::from(["unchecked", "uncheckedbare"].map(String::from))
        );
    }

    /// ENG-464 (sol r2 tests): a dependency edge whose target has no row is collected by
    /// `UnknownFacts::of` itself (production's collection, not an assigned field), and the
    /// reach climbs from it to the workspace caller.
    #[test]
    fn of_collects_a_dependency_target_with_no_row() {
        use crate::engine::l5::test_support::{call_site, routine};
        use crate::program::model::taxonomy::Resolution as R;
        let mut ws = routine("ws", "procedure");
        ws.call_sites.push(call_site("ws/cs0", "Dep", vec![]));
        let mut dep = routine("dep", "procedure");
        dep.call_sites.push(call_site("dep/cs0", "Ghost", vec![]));
        let rows = vec![ws, dep];
        let mut primary = alt("ws/cs0", Some("dep"), R::Resolved);
        primary.from = "ws".into();
        let mut dependency = alt("dep/cs0", Some("ghost"), R::Resolved);
        dependency.dispatch_kind = crate::program::model::taxonomy::DispatchKind::Direct;
        dependency.from = "dep".into();
        dependency.from_ix = crate::program::model::ix::RoutineIx(1);
        let facts = UnknownFacts::of(&rows, None, &[primary], &[dependency]);
        assert_eq!(facts.dependency_rowless, vec![(1, "ghost".to_string())]);
        assert!(facts.sites.is_empty(), "precondition: no unknown site");
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.entry("ws").or_default().push((Some("ws/cs0"), "dep"));
        let u = UnknownCode::build(&facts, &fwd, &rows, &by_id);
        assert!(["ghost", "dep", "ws"].iter().all(|r| u.reach.contains(r)));
    }

    /// ENG-464 (sol r2 item 5): the dependency pass indexes each caller's call sites once: one
    /// routine with N targeted calls costs O(N), not N² (a scan of the caller's sites per edge).
    #[test]
    fn the_dependency_pass_is_linear_in_a_routines_calls() {
        use crate::engine::l5::test_support::{call_site, routine};
        use crate::program::model::taxonomy::Resolution as R;
        const N: usize = 200;
        let mut dep = routine("dep", "procedure");
        let mut edges = Vec::new();
        for i in 0..N {
            let id = format!("dep/cs{i}");
            dep.call_sites.push(call_site(&id, "T", vec![]));
            let mut e = alt(&id, Some("t"), R::Resolved);
            e.from = "dep".into();
            edges.push(e);
        }
        let rows = vec![dep, routine("t", "procedure")];
        let (facts, work) = UnknownFacts::of_counted(&rows, None, &[], &edges);
        assert_eq!(facts.dependency_calls.len(), N, "precondition");
        assert!(work <= 3 * N as u64, "work {work} for {N} calls");
    }

    /// ENG-464 (sol r3 S3): the reach's `fwd` pass indexes each caller's call sites once to
    /// tell its checked runs: one routine with N calls costs O(N), not N².
    #[test]
    fn the_fwd_pass_is_linear_in_a_routines_calls() {
        use crate::engine::l5::test_support::{call_site, routine};
        const N: usize = 200;
        let ids: Vec<String> = (0..N).map(|i| format!("ws/cs{i}")).collect();
        let mut ws = routine("ws", "procedure");
        for id in &ids {
            ws.call_sites.push(call_site(id, "T", vec![]));
        }
        let rows = vec![ws, routine("t", "procedure")];
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.entry("ws")
            .or_default()
            .extend(ids.iter().map(|s| (Some(s.as_str()), "t")));
        let facts = UnknownFacts::default();
        let (_, work) = UnknownCode::build_counted(&facts, &fwd, &rows, &by_id, false);
        assert!(work >= N as u64, "precondition: every edge looked up");
        assert!(work <= 3 * N as u64, "work {work} for {N} calls");
    }

    /// ENG-1026: the workspace hands both procedures of the dependency a temporary record. The dependency
    /// itself hands both a stored one: from a routine the workspace runs, and from one nobody reads.
    /// Break: b57 (no `dependency_calls`), here and in the next test.
    #[test]
    fn a_dependencys_own_calls_count_as_callers() {
        const DEP: &str = r#"table 50870 "PD Row" { fields { field(1; K; Integer) { } } }
codeunit 50871 "PD Lib"
{
    procedure Called(var Row: Record "PD Row" temporary) begin Row.Insert(); end;
    procedure Uncalled(var Row: Record "PD Row" temporary) begin Row.Insert(); end;
}
codeunit 50872 "PD Own"
{
    procedure Runs() var Row: Record "PD Row"; Lib: Codeunit "PD Lib"; begin Lib.Called(Row); end;
    procedure Never() var Row: Record "PD Row"; Lib: Codeunit "PD Lib"; begin Lib.Uncalled(Row); end;
}"#;
        const WS: &str = r#"codeunit 50880 "PD Ws"
{
    procedure Start()
    var
        TempRow: Record "PD Row" temporary;
        Lib: Codeunit "PD Lib";
        Own: Codeunit "PD Own";
    begin
        Lib.Called(TempRow);
        Lib.Uncalled(TempRow);
        Own.Runs();
    end;
}"#;
        let dep = r#"{"id":"37373737-0000-4000-8000-000000000078","name":"PD","publisher":"t","version":"1.0.0.0"}"#;
        let app = format!(
            r#"{{"id":"37373737-0000-4000-8000-000000000079","name":"PW","publisher":"t","version":"1.0.0.0","dependencies":[{dep}]}}"#
        );
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in [
            ("dep/app.json", dep),
            ("dep/a.al", DEP),
            ("ws/app.json", &app),
            ("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#),
            ("ws/a.al", WS),
        ] {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let inputs = crate::program::inputs::WorkspaceInputs::read(
            &dir.path().join("ws"),
            &Default::default(),
        );
        let base = crate::engine::l4::capability_cone::build_cross_app_base(&inputs)
            .unwrap_or_else(|_| panic!("cross-app base"));
        let model = &base.resolved;
        let handed = HandedRecords::build(model, base.rel().cone());
        let of = |name: &str| {
            let mut named = model.workspace.routines.iter().filter(|r| r.name == name);
            handed.of(&named.next().expect("a row").id, 0)
        };
        assert_eq!(of("Called"), Handed::Physical);
        assert_eq!(of("Uncalled"), Handed::Undecided);
        // ENG-1073: the dependency's other callers are not all seen.
        for r in &model.workspace.routines {
            assert_eq!(handed.alike(&r.id), [], "{}", r.name);
        }
    }

    /// ENG-1073: a dependency can only hold an interface it knows. `Impl`'s `Take` gets a temporary record
    /// from the workspace; is that every caller? For `prove` (`of`) it never is here (ENG-1093); without
    /// `temporary` on the parameter that half would hold by itself ([`declares_temporary`]).
    #[test]
    fn a_dependency_does_not_call_through_the_workspaces_own_interface() {
        const DEP: &str = r#"table 50893 "PI Row" { fields { field(1; K; Integer) { } } }
interface "PI Theirs" { procedure Take(var Row: Record "PI Row" temporary); }
interface "PI Theirs Too" { procedure Other(); }
interface "PI Both" { procedure Take(var Row: Record "PI Row" temporary); }"#;
        let answer = |interfaces: &str, implements: &str, all_loaded: bool| {
            let ws = format!(
                r#"{interfaces}
codeunit 50894 "PI Impl" implements {implements}
{{
    procedure Take(var Row: Record "PI Row" temporary) begin Row.Insert(); end;
    procedure Other() begin end;
}}
codeunit 50895 "PI Ws"
{{
    procedure Start() var TempRow: Record "PI Row" temporary; Impl: Codeunit "PI Impl"; begin Impl.Take(TempRow); end;
}}"#
            );
            let dep = r#"{"id":"37373737-0000-4000-8000-000000000083","name":"PID","publisher":"t","version":"1.0.0.0"}"#;
            let more = if all_loaded {
                ""
            } else {
                r#",{"id":"37373737-0000-4000-8000-000000000085","name":"PIM","publisher":"t","version":"1.0.0.0"}"#
            };
            let app = format!(
                r#"{{"id":"37373737-0000-4000-8000-000000000084","name":"PIW","publisher":"t","version":"1.0.0.0","dependencies":[{dep}{more}]}}"#
            );
            let dir = tempfile::tempdir().unwrap();
            for (path, text) in [
                ("dep/app.json", dep),
                ("dep/a.al", DEP),
                ("ws/app.json", &app),
                ("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#),
                ("ws/a.al", &ws),
            ] {
                let path = dir.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let inputs = crate::program::inputs::WorkspaceInputs::read(
                &dir.path().join("ws"),
                &Default::default(),
            );
            let base = crate::engine::l4::capability_cone::build_cross_app_base(&inputs)
                .unwrap_or_else(|_| panic!("cross-app base"));
            let model = &base.resolved;
            let mut take = model
                .workspace
                .routines
                .iter()
                .filter(|r| r.name == "Take" && r.object_type == "Codeunit");
            let id = &take.next().expect("a row").id;
            let handed = HandedRecords::build(model, base.rel().cone());
            (handed.of(id, 0), !handed.alike(id).is_empty())
        };
        let ours = r#"interface "PI Ours" { procedure Take(var Row: Record "PI Row" temporary); }"#;
        let extends =
            |base: &str| format!(r#"interface "PI Ours" extends "{base}" {{ procedure Mine(); }}"#);
        let named =
            r#"interface "PI Both" { procedure Take(var Row: Record "PI Row" temporary); }"#;
        // `Far` hands its record on to `Take`; `calls` may run it.
        let far = |calls: &str| {
            format!(
                r#"{ours}
interface "PI Far" {{ procedure Far(var Row: Record "PI Row" temporary); }}
codeunit 50896 "PI Fwd" implements "PI Far"
{{
    procedure Far(var Row: Record "PI Row" temporary) var Impl: Codeunit "PI Impl"; begin Impl.Take(Row); end;
    {calls}
}}"#
            )
        };
        let sure = (Handed::Undecided, true);
        let open = (Handed::Undecided, false);
        for (name, interfaces, implements, expected) in [
            ("our own", ours, r#""PI Ours""#, sure),
            (
                "our own, and a dependency's without the member",
                ours,
                r#""PI Ours", "PI Theirs Too""#,
                sure,
            ),
            ("a dependency's", "", r#""PI Theirs""#, open),
            ("both, ours first", ours, r#""PI Ours", "PI Theirs""#, open),
            ("both, ours last", ours, r#""PI Theirs", "PI Ours""#, open),
            (
                "our own extends a dependency's",
                &extends("PI Theirs"),
                r#""PI Ours""#,
                open,
            ),
            (
                "our own declares it too, and extends a dependency's",
                &ours.replace("\"PI Ours\"", "\"PI Ours\" extends \"PI Theirs\""),
                r#""PI Ours""#,
                open,
            ),
            ("one that is not loaded", "", r#""PI Not There""#, open),
            (
                "our own, and one that is not loaded",
                ours,
                r#""PI Ours", "PI Not There""#,
                open,
            ),
            (
                "our own extends one that is not loaded",
                &extends("PI Not There"),
                r#""PI Ours""#,
                open,
            ),
            ("one name in both apps", named, r#""PI Both""#, open),
            (
                "our own, handed on by one nobody calls",
                &far(""),
                r#""PI Ours""#,
                open,
            ),
            (
                "our own, handed on by one that is called",
                &far(
                    r#"procedure Go() var TempRow: Record "PI Row" temporary; begin Far(TempRow); end;"#,
                ),
                r#""PI Ours""#,
                sure,
            ),
        ] {
            assert_eq!(answer(interfaces, implements, true), expected, "{name}");
        }
        assert_eq!(
            answer(ours, r#""PI Ours""#, false),
            open,
            "a package is missing"
        );
    }

    /// ENG-1026: a workspace-only build reads no dependency, so nobody sees whether one calls `Behind`
    /// through its interface. `Plain` it cannot name.
    #[test]
    fn a_workspace_only_build_misses_what_a_dependency_hands_over() {
        const WS: &str = r#"table 50885 "PO Row" { fields { field(1; K; Integer) { } } }
codeunit 50886 "PO Impl" implements "PO Sink"
{
    procedure Behind(var Row: Record "PO Row" temporary) begin Row.Insert(); end;
}
codeunit 50887 "PO Own"
{
    procedure Plain(var Row: Record "PO Row" temporary) begin Row.Insert(); end;
    procedure Uncalled(var Row: Record "PO Row" temporary) begin Both(Row); end;
    procedure Both(var Row: Record "PO Row" temporary) begin Row.Insert(); end;
}
codeunit 50888 "PO Ws"
{
    procedure Start()
    var
        TempRow: Record "PO Row" temporary;
        Impl: Codeunit "PO Impl";
        Own: Codeunit "PO Own";
    begin
        Impl.Behind(TempRow);
        Own.Plain(TempRow);
        Own.Both(TempRow);
    end;
}"#;
        let app = r#"{"id":"37373737-0000-4000-8000-000000000081","name":"POW","publisher":"t","version":"1.0.0.0","dependencies":[{"id":"37373737-0000-4000-8000-000000000080","name":"PO","publisher":"t","version":"1.0.0.0"}]}"#;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.json"), app).unwrap();
        std::fs::write(dir.path().join("a.al"), WS).unwrap();
        let model =
            crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(
                dir.path(),
            )
            .expect("a model");
        let handed = HandedRecords::build(&model, &[]);
        let of = |name: &str| {
            let mut named = model.workspace.routines.iter().filter(|r| r.name == name);
            handed.of(&named.next().expect("a row").id, 0)
        };
        assert_eq!(of("Behind"), Handed::Undecided);
        assert_eq!(of("Plain"), Handed::Temporary);
        // ENG-1104: nobody is seen to call the public `Uncalled`, which hands its record on to it.
        assert_eq!(of("Both"), Handed::Undecided);
    }

    /// ENG-1026: `Near`, `Far` and `Behind`, which `Far` hands its record on to, get a temporary record from
    /// every caller seen. Each kind of doubt is one more caller nobody sees: no proof for the routine it
    /// may call, nor for one behind it. (`#if` in a call: `cli_if_inside_call`; dependencies: above.)
    /// Breaks: b40 (calls that did not resolve), b41 (expressions), b42 (lost code), b43 (a call with an
    /// edge to one implementation only).
    #[test]
    fn a_caller_nobody_sees_leaves_no_proof_of_temporary() {
        const T: Handed = Handed::Temporary;
        const U: Handed = Handed::Undecided;
        let answers = |lost: &str, objects: &str| {
            let ws = format!(
                r#"table 50890 "PU Row" {{ fields {{ field(1; K; Integer) {{ }} }} }}
interface "PU Sink" {{ procedure Near(var Row: Record "PU Row" temporary; N: Decimal): Integer; }}
codeunit 50891 "PU Own" implements "PU Sink"
{{
    procedure Near(var Row: Record "PU Row" temporary; N: Decimal): Integer begin Row.Insert(); end;
    procedure Behind(var Row: Record "PU Row" temporary) begin Row.Insert(); end;
    procedure Far(var Row: Record "PU Row" temporary) begin Behind(Row); end;
}}
codeunit 50892 "PU Ws"
{{
    procedure Start()
    var
        TempRow: Record "PU Row" temporary;
        Stored: Record "PU Row";
        Own: Codeunit "PU Own";
        Lost: Codeunit "PU Not There";
        Sink: Interface "PU Sink";
        Kind: Enum "PU Kind";
    begin
        Own.Near(TempRow, 1.5);
        Own.Far(TempRow);
        {lost}
    end;
}}"#
            );
            let dir = tempfile::tempdir().unwrap();
            let app = r#"{"id":"37373737-0000-4000-8000-000000000082","name":"PU","publisher":"t","version":"1.0.0.0"}"#;
            std::fs::write(dir.path().join("app.json"), app).unwrap();
            std::fs::write(dir.path().join("a.al"), ws).unwrap();
            std::fs::write(dir.path().join("b.al"), objects).unwrap();
            let model =
                crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(
                    dir.path(),
                )
                .expect("a model");
            let handed = HandedRecords::build(&model, &[]);
            ["Near", "Far", "Behind"].map(|name| {
                let mut named = model
                    .workspace
                    .routines
                    .iter()
                    .filter(|r| r.name == name && r.object_type == "Codeunit");
                let id = &named.next().expect("a row").id;
                let of = handed.of(id, 0);
                // ENG-1073: the same doubt takes d1's answer away.
                let alike: &[_] = if of == T { &[(0, T)] } else { &[] };
                assert_eq!(handed.alike(id), alike, "{name}, {lost}");
                of
            })
        };
        let page = r#"page 50893 "PU Page"
{
    layout { area(Content) { field(X; Own.Near(Row, 2.5)) { } } }
    var
        Row: Record "PU Row";
        Own: Codeunit "PU Own";
}"#;
        let broken = r#"codeunit 50894 "PU Broken"
{
    procedure Gone()
    begin
        if then ( := ;
    end;
"#;
        let kinds = r#"enum 50895 "PU Kind" implements "PU Sink"
{
    value(0; Ours) { Implementation = "PU Sink" = "PU Own"; }
    value(1; Theirs) { Implementation = "PU Sink" = "PU Not There"; }
}"#;
        let mut wrong = Vec::new();
        for (name, lost, objects, expected) in [
            ("no doubt", "", "", [T, T, T]),
            (
                "an unknown receiver",
                "Lost.Near(Stored, 2.5);",
                "",
                [U, T, T],
            ),
            ("the same, handed on", "Lost.Far(Stored);", "", [T, U, U]),
            ("an expression on a page", "", page, [U, T, T]),
            ("lost code", "", broken, [U, U, U]),
            (
                "an implementation that is not there",
                "Sink := Kind; Sink.Near(TempRow, 2.5);",
                kinds,
                [U, T, T],
            ),
        ] {
            let got = answers(lost, objects);
            if got != expected {
                wrong.push(format!("{name}: {got:?}, not {expected:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// ENG-464 (ENG-473 folded in, sol review4 #2): `Helper` has two `#if` alternatives (two rows
    /// with one id, each owning its sites): the FIRST runs unknown code (a call no edge resolves,
    /// as an unchecked dynamic `Codeunit.Run(Id)`), the LAST only a known call. The by-id map
    /// keeps the last row; the reach must still seed `Helper` from the first and climb to `Root`.
    /// Stated by hand: the CLI fixtures declare no preprocessor alternatives.
    #[test]
    fn an_unknown_site_in_any_if_alternative_seeds_the_routine() {
        use crate::engine::l5::test_support::{call_site, routine};
        use crate::program::model::taxonomy::Resolution as R;
        let mut first = routine("helper", "procedure");
        first
            .call_sites
            .push(call_site("helper/a0", "Codeunit.Run", vec![]));
        let mut last = routine("helper", "procedure");
        last.call_sites
            .push(call_site("helper/b0", "D.Builtins", vec![]));
        let mut root = routine("root", "procedure");
        root.call_sites
            .push(call_site("root/cs0", "Helper", vec![]));
        let rows = vec![first, last, root, routine("t", "procedure")];
        let mut known = alt("helper/b0", Some("t"), R::Resolved);
        known.from = "helper".into();
        known.from_ix = crate::program::model::ix::RoutineIx(1);
        let mut call = alt("root/cs0", Some("helper"), R::Resolved);
        call.from = "root".into();
        call.from_ix = crate::program::model::ix::RoutineIx(2);
        let facts = UnknownFacts::of(&rows, None, &[known, call], &[]);
        let sites: BTreeSet<&str> = facts.sites.iter().map(String::as_str).collect();
        assert_eq!(sites, BTreeSet::from(["helper/a0"]), "precondition");
        // The last row per id, as transaction spans pass it.
        let by_id: HashMap<&str, &ModelRoutine> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        assert!(
            by_id["helper"].call_sites[0].id == "helper/b0",
            "precondition: the map keeps the last alternative"
        );
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.entry("root")
            .or_default()
            .push((Some("root/cs0"), "helper"));
        fwd.entry("helper")
            .or_default()
            .push((Some("helper/b0"), "t"));
        let u = UnknownCode::build(&facts, &fwd, &rows, &by_id);
        assert!(
            u.reach.contains("helper") && u.reach.contains("root"),
            "{:?}",
            u.reach
        );
    }
}
