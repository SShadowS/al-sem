//! L4 summary runner (R3a-2).
//!
//! Originally ported al-sem's `src/engine/summary-runner.ts` (`computeSummaries` /
//! `runSummaries` — the SCC walk, the per-SCC JACOBI fixed-point loop,
//! the fingerprint, the `composeRoutineCtx`, the parameterRoles cross-call
//! composition) and `src/engine/summary-engine.ts`
//! (`baseIntraproceduralSummaryCtx` / `computeRecordRolesCtx`). Since Task B1
//! (l4-dbeffect-store-and-retirement), `db_effects` / `uncertainties` /
//! `has_unresolved_calls` are computed by the closed-form v2 `EffectStore`
//! solver ([`compute_summaries_v2`]) — that JACOBI transfer function and its
//! per-pass fingerprint TRACE oracle (R3a-2 Rev 2 #3) are retired along with it.
//!
//! ## JACOBI discipline still governs the roles-ONLY fixpoint
//!
//! `parameter_roles` is still computed by a per-SCC JACOBI fixed-point loop
//! ([`run_one_scc_roles`]) — the ONE fixpoint remaining in this file. Each pass
//! FREEZES the entire prior-pass roles map; ALL reads within a pass see the
//! frozen snapshot; writes go to a NEW map; maps swap at end of pass. This is
//! JACOBI, NOT Gauss-Seidel — the `snapshot` inside the loop MUST be the frozen
//! PRIOR-pass state (taken by `mem::take`, so reads cannot see this pass's
//! writes); the next-pass accumulator must ONLY be written, never read, during
//! a pass. There is no trace oracle for this fixpoint (roles convergence is
//! checked by [`roles_change_key`], not a per-pass fingerprint sequence).

use al_syntax::IdentifierFoldExt;
use std::collections::{HashMap, HashSet};

use super::combined_graph::PrimaryGraph;
use super::db_effect_solver::{
    build_rvid_by_opid, seed_fixed_leaf_rows, seed_row, solve_scc_db_effects,
};
use super::effect_lattice::{EffectPresence, effect_key_of, join_presence};
use super::effect_store::{SummaryBundle, SummaryBundleBuilder};
use super::effect_universe::{EffectIdentity, GrowingEffectUniverse};
use super::event_dispatch::{
    DispatchKind, ParamDispatch, dispatch_bindings, optional_load, shared_event_ids,
};
use super::routine_interner::RoutineInterner;
use super::scc::SccResult;
use super::summary::{
    DbEffect, FieldList, PRoutineSummaryCore, RecordRoleSummary, RoutineSummary, TempState,
    Uncertainty, project_routine_summary_core_internal, summary_change_key,
};
use crate::engine::perf_trace as pt;
use crate::program::body::features::PCallSite;
use crate::program::model::calls::UpgradedBinding;
use crate::program::model::event_param_temp::event_param_names_match;
use crate::program::model::projection;
use crate::program::model::workspace::{ModelParameter, ModelRoutine};
use serde_json::json;

const MAX_FIXED_POINT_ITERATIONS: usize = 1000;

#[cfg(test)]
thread_local! {
    static ROLES_CAP_OVERRIDE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The roles Jacobi round cap: `MAX_FIXED_POINT_ITERATIONS`, or the test
/// override set by [`with_roles_iteration_cap`].
fn roles_iteration_cap() -> usize {
    #[cfg(test)]
    if let Some(cap) = ROLES_CAP_OVERRIDE.with(|c| c.get()) {
        return cap;
    }
    MAX_FIXED_POINT_ITERATIONS
}

/// Run `f` with the roles round cap forced to `cap` (#107 Design 5: no corpus
/// SCC caps, so the capped branch is reachable only this way). A thread-local
/// restored on exit by a drop guard; the solver runs on the calling thread.
#[cfg(test)]
pub(crate) fn with_roles_iteration_cap<R>(cap: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ROLES_CAP_OVERRIDE.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(ROLES_CAP_OVERRIDE.with(|c| c.replace(Some(cap))));
    f()
}

/// `ALSEM_SUMMARIES_CENSUS=1` — attribution inside the
/// `context.compute_summaries` span (~9.9 s of ~66 s on BC Base App 8020, and
/// the largest span in the run with NO attribution at all).
///
/// A span measures a REGION, not which line inside it costs. This splits the
/// region into the phases it is actually made of: the caller's `field_index`
/// build, then — inside [`compute_summaries_v2_bundle_with_leaves`] — the
/// per-routine scaffolding prologue (six separate maps, each its own counter),
/// the per-Tarjan-SCC loop (roles fixpoint / closed-form db-effect solve /
/// member assembly), and the freeze+finish epilogue.
///
/// Every timer goes through [`start`]/[`add_since`], which take no `Instant` at
/// all when the census is off — the per-SCC probes would otherwise be ~4 clock
/// reads per SCC on a corpus with tens of thousands of SCCs, i.e. a probe that
/// distorts the number it reports (`cones_census`'s own doc records the 1.8 s
/// this cost there).
pub(crate) mod summaries_census {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Phase 0 — the caller's own work inside the span (`detector_context`'s
    /// `FieldIndex` build, which lowercases every field name in the workspace).
    pub(crate) static FIELD_INDEX_NANOS: AtomicU64 = AtomicU64::new(0);

    // --- Prologue: the per-routine scaffolding maps, one counter each. ---
    pub(crate) static ROUTINES_BY_ID_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static BODY_AVAIL_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static BASE_SUMMARIES_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static STABLE_MAP_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static INTERNER_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static UNC_EDGES_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SEED_LEAVES_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static RVID_NANOS: AtomicU64 = AtomicU64::new(0);

    // --- The per-Tarjan-SCC loop. ---
    pub(crate) static ROLES_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_NANOS: AtomicU64 = AtomicU64::new(0);
    /// The member-assembly tail of each SCC iteration (`RoutineSummary` build +
    /// `v2_map.insert`) — inside the loop but covered by neither timer above.
    pub(crate) static ASSEMBLE_NANOS: AtomicU64 = AtomicU64::new(0);

    // --- Inside `db_solver`: the per-effective-SCC pipeline
    // (`solve_scc_db_effects` -> `solve_one_effective_scc`). ---
    pub(crate) static DB_EFFSCC_NANOS: AtomicU64 = AtomicU64::new(0);
    /// The multi-sibling general path's `settled.clone()` + its per-solved-member
    /// re-insert — the only place a whole workspace-sized map is copied per SCC.
    pub(crate) static DB_LOCALSETTLED_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_PD_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_UNION_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_VIA_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_PDVIA_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_SIDE_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_WRITE_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_OUT_NANOS: AtomicU64 = AtomicU64::new(0);
    /// How many Tarjan SCCs took the multi-sibling general path (the one that
    /// clones `settled`), vs the single-effective-SCC fast path.
    pub(crate) static DB_MULTI_EFF_SCCS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DB_EFF_SCC_SOLVES: AtomicU64 = AtomicU64::new(0);

    // --- Inside `side_facts` (the dominant db_solver phase). ---
    /// The per-member production loop, split three ways.
    pub(crate) static SF_BASE_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SF_EDGE_NANOS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SF_UNCEDGE_NANOS: AtomicU64 = AtomicU64::new(0);
    /// The final per-member assembly: `shared_vec.clone()` + extend + dedupe.
    pub(crate) static SF_ASSEMBLE_NANOS: AtomicU64 = AtomicU64::new(0);
    /// Populations these times are per. Accumulated in plain locals inside
    /// `solve_side_facts` and folded in with ONE `fetch_add` per call, so a
    /// per-edge / per-uncertainty counter never touches an atomic on the hot path.
    pub(crate) static SF_EDGES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SF_SHARED_INSERTS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SF_OPAQUE_PUSHES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SF_DEDUPE_ELEMS: AtomicU64 = AtomicU64::new(0);
    /// Elements COPIED by `shared_vec.clone()`. Since the last member of each
    /// effective SCC takes `shared_vec` by MOVE, this counts only the copies
    /// that are still made; `SF_SHARED_MOVED_ELEMS` counts the ones that are
    /// not. The two together are the population the pre-move code cloned, so a
    /// drop here reads as a saving rather than as a vanished counter.
    pub(crate) static SF_SHARED_CLONE_ELEMS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SF_SHARED_MOVED_ELEMS: AtomicU64 = AtomicU64::new(0);
    /// Elements ACTUALLY emitted by `solve_side_facts` (post-dedupe), the
    /// materialization a record-carrying design has to pay no matter what.
    pub(crate) static SF_OUTPUT_ELEMS: AtomicU64 = AtomicU64::new(0);
    /// `uncertainty_key` collisions where the two records DIFFER — the only case
    /// `dedupe_uncertainties`' last-write-wins is observable (the key is
    /// `kind|at`, dropping `interface_name` and the losing id fields). Measured
    /// **0** on both 8020 and DO. NOT gated and free: `fold_shared` compares the
    /// stored record instead of overwriting it, so this increments only on the
    /// branch that comparison already has to take.
    pub(crate) static SF_KEY_CONFLICTS: AtomicU64 = AtomicU64::new(0);

    // --- Epilogue. ---
    pub(crate) static FINISH_NANOS: AtomicU64 = AtomicU64::new(0);

    // --- Populations (what the times are per). ---
    pub(crate) static ROUTINES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static SCCS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static MEMBERS_ASSEMBLED: AtomicU64 = AtomicU64::new(0);
    pub(crate) static BASE_SUMMARIES_BUILT: AtomicU64 = AtomicU64::new(0);
    pub(crate) static RVID_ENTRIES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static FIELD_INDEX_ENTRIES: AtomicU64 = AtomicU64::new(0);

    // --- Event dispatch (#107 Measurement step 6). Counted only when on. ---
    static DISPATCH_PUBLISHERS: AtomicU64 = AtomicU64::new(0);
    /// Dispatching publishers with their own body (expected 0, Design 6).
    static DISPATCH_NONEMPTY_BODY: AtomicU64 = AtomicU64::new(0);
    /// Bindings per (publisher, record parameter): 1, 2, 3, 4, more than 4.
    /// A parameter made unseen by an opaque subscriber is not counted here.
    static BINDINGS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
    static BINDINGS_MAX: AtomicU64 = AtomicU64::new(0);
    /// Exact parameters of a publisher the walker composes (Design 4).
    static PATH_EXACT_WALKER: AtomicU64 = AtomicU64::new(0);
    /// Exact parameters of a `fixed_roles` publisher: presence facts only
    /// (Design 6), no walker.
    static PATH_EXACT_FIXED: AtomicU64 = AtomicU64::new(0);
    /// Unseen parameters of a publisher with an opaque subscriber or an event
    /// id another publisher shares (an overload sibling).
    static PATH_UNSEEN_OPAQUE: AtomicU64 = AtomicU64::new(0);
    static PATH_UNSEEN_TOO_MANY: AtomicU64 = AtomicU64::new(0);
    /// Exact parameters with an isolated binding (path-opaque, no walker).
    static PATH_ISOLATED: AtomicU64 = AtomicU64::new(0);
    static SEQUENCES: AtomicU64 = AtomicU64::new(0);
    static SEQUENCES_MAX: AtomicU64 = AtomicU64::new(0);
    /// Roles Jacobi rounds in recursive SCCs with a dispatching member.
    static DISPATCH_SCC_ROUNDS: AtomicU64 = AtomicU64::new(0);
    static DISPATCH_SCCS: AtomicU64 = AtomicU64::new(0);
    /// `event-dispatch` edges whose merged readings disagree on a condition
    /// (`EventEdge::mixed_readings`), per combined-graph build.
    static MIXED_READINGS: AtomicU64 = AtomicU64::new(0);

    fn count(c: &AtomicU64, v: u64) {
        if enabled() {
            c.fetch_add(v, Ordering::Relaxed);
        }
    }

    fn count_max(total: &AtomicU64, add: u64, max: &AtomicU64, v: u64) {
        if enabled() {
            total.fetch_add(add, Ordering::Relaxed);
            max.fetch_max(v, Ordering::Relaxed);
        }
    }

    pub(crate) fn bindings_per_param(n: usize) {
        count_max(&BINDINGS[n.clamp(1, 5) - 1], 1, &BINDINGS_MAX, n as u64);
    }

    pub(crate) fn sequences_enumerated(n: usize) {
        count_max(&SEQUENCES, n as u64, &SEQUENCES_MAX, n as u64);
    }

    pub(crate) fn mixed_readings() {
        count(&MIXED_READINGS, 1);
    }

    pub(crate) fn dispatch_scc_rounds(rounds: usize) {
        count(&DISPATCH_SCCS, 1);
        count(&DISPATCH_SCC_ROUNDS, rounds as u64);
    }

    /// One solve's dispatching publishers, as `(has_body, fixed_roles, pds)`:
    /// how many, how many have a body, and which path each `ParamDispatch`
    /// takes.
    pub(crate) fn dispatch_publishers<'a>(
        publishers: impl Iterator<Item = (bool, bool, &'a [super::ParamDispatch])>,
    ) {
        use super::DispatchKind;
        if !enabled() {
            return;
        }
        for (has_body, fixed, pds) in publishers {
            count(&DISPATCH_PUBLISHERS, 1);
            count(&DISPATCH_NONEMPTY_BODY, u64::from(has_body));
            for pd in pds {
                let c = match &pd.kind {
                    DispatchKind::Unseen { too_many: true } => &PATH_UNSEEN_TOO_MANY,
                    DispatchKind::Unseen { too_many: false } => &PATH_UNSEEN_OPAQUE,
                    DispatchKind::Exact(b) if b.iter().any(|b| b.path_opaque) => &PATH_ISOLATED,
                    DispatchKind::Exact(_) if fixed => &PATH_EXACT_FIXED,
                    DispatchKind::Exact(_) => &PATH_EXACT_WALKER,
                };
                count(c, 1);
            }
        }
    }

    pub(crate) fn enabled() -> bool {
        static E: OnceLock<bool> = OnceLock::new();
        *E.get_or_init(|| std::env::var("ALSEM_SUMMARIES_CENSUS").as_deref() == Ok("1"))
    }

    pub(crate) fn add(c: &AtomicU64, v: u64) {
        c.fetch_add(v, Ordering::Relaxed);
    }

    /// A timer ONLY when the census is enabled — off-census this is a bool load
    /// and a `None`, so no clock is read on any of the per-SCC probe sites.
    pub(crate) fn start() -> Option<std::time::Instant> {
        enabled().then(std::time::Instant::now)
    }

    /// Charge `t`'s elapsed time to `c`, if the census is on.
    pub(crate) fn add_since(c: &AtomicU64, t: Option<std::time::Instant>) {
        if let Some(t) = t {
            c.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }

    pub(crate) fn report() {
        if !enabled() {
            return;
        }
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let ms = |n: u64| n as f64 / 1e6;

        let field_index = g(&FIELD_INDEX_NANOS);
        let routines_by_id = g(&ROUTINES_BY_ID_NANOS);
        let body_avail = g(&BODY_AVAIL_NANOS);
        let base = g(&BASE_SUMMARIES_NANOS);
        let stable = g(&STABLE_MAP_NANOS);
        let interner = g(&INTERNER_NANOS);
        let unc_edges = g(&UNC_EDGES_NANOS);
        let seed = g(&SEED_LEAVES_NANOS);
        let rvid = g(&RVID_NANOS);
        let roles = g(&ROLES_NANOS);
        let db = g(&DB_NANOS);
        let assemble = g(&ASSEMBLE_NANOS);
        let finish = g(&FINISH_NANOS);

        let prologue =
            routines_by_id + body_avail + base + stable + interner + unc_edges + seed + rvid;
        let loop_total = roles + db + assemble;
        let total = field_index + prologue + loop_total + finish;
        let pct = |n: u64| {
            if total == 0 {
                0.0
            } else {
                100.0 * n as f64 / total as f64
            }
        };

        eprintln!(
            "[summaries-census] routines={} sccs={} members_assembled={} phases_total={:.1}ms",
            g(&ROUTINES),
            g(&SCCS),
            g(&MEMBERS_ASSEMBLED),
            ms(total),
        );
        eprintln!(
            "[summaries-census] field_index={:.1}ms ({:.1}%) prologue={:.1}ms ({:.1}%) scc_loop={:.1}ms ({:.1}%) finish={:.1}ms ({:.1}%)",
            ms(field_index),
            pct(field_index),
            ms(prologue),
            pct(prologue),
            ms(loop_total),
            pct(loop_total),
            ms(finish),
            pct(finish),
        );
        eprintln!(
            "[summaries-census]   prologue: routines_by_id={:.1}ms body_avail={:.1}ms base_summaries={:.1}ms x{} stable_map={:.1}ms",
            ms(routines_by_id),
            ms(body_avail),
            ms(base),
            g(&BASE_SUMMARIES_BUILT),
            ms(stable),
        );
        eprintln!(
            "[summaries-census]   prologue: interner={:.1}ms unc_edges={:.1}ms seed_leaves={:.1}ms rvid_by_opid={:.1}ms (entries={})",
            ms(interner),
            ms(unc_edges),
            ms(seed),
            ms(rvid),
            g(&RVID_ENTRIES),
        );
        eprintln!(
            "[summaries-census]   scc_loop: roles={:.1}ms ({:.1}%) db_solver={:.1}ms ({:.1}%) assemble={:.1}ms ({:.1}%)",
            ms(roles),
            pct(roles),
            ms(db),
            pct(db),
            ms(assemble),
            pct(assemble),
        );
        eprintln!(
            "[summaries-census]   db_solver: eff_sccs={:.1}ms local_settled={:.1}ms (multi_eff_sccs={}) solves={}",
            ms(g(&DB_EFFSCC_NANOS)),
            ms(g(&DB_LOCALSETTLED_NANOS)),
            g(&DB_MULTI_EFF_SCCS),
            g(&DB_EFF_SCC_SOLVES),
        );
        eprintln!(
            "[summaries-census]   db_solver: pd_reach={:.1}ms ({:.1}%) union={:.1}ms ({:.1}%) via={:.1}ms ({:.1}%) pd_via={:.1}ms ({:.1}%)",
            ms(g(&DB_PD_NANOS)),
            pct(g(&DB_PD_NANOS)),
            ms(g(&DB_UNION_NANOS)),
            pct(g(&DB_UNION_NANOS)),
            ms(g(&DB_VIA_NANOS)),
            pct(g(&DB_VIA_NANOS)),
            ms(g(&DB_PDVIA_NANOS)),
            pct(g(&DB_PDVIA_NANOS)),
        );
        eprintln!(
            "[summaries-census]   db_solver: side_facts={:.1}ms ({:.1}%) write_rows={:.1}ms ({:.1}%) out_assemble={:.1}ms ({:.1}%)",
            ms(g(&DB_SIDE_NANOS)),
            pct(g(&DB_SIDE_NANOS)),
            ms(g(&DB_WRITE_NANOS)),
            pct(g(&DB_WRITE_NANOS)),
            ms(g(&DB_OUT_NANOS)),
            pct(g(&DB_OUT_NANOS)),
        );
        eprintln!(
            "[summaries-census]   side_facts: base={:.1}ms ({:.1}%) edges={:.1}ms ({:.1}%) unc_edges={:.1}ms ({:.1}%) assemble={:.1}ms ({:.1}%)",
            ms(g(&SF_BASE_NANOS)),
            pct(g(&SF_BASE_NANOS)),
            ms(g(&SF_EDGE_NANOS)),
            pct(g(&SF_EDGE_NANOS)),
            ms(g(&SF_UNCEDGE_NANOS)),
            pct(g(&SF_UNCEDGE_NANOS)),
            ms(g(&SF_ASSEMBLE_NANOS)),
            pct(g(&SF_ASSEMBLE_NANOS)),
        );
        eprintln!(
            "[summaries-census]   side_facts pop: edges={} shared_inserts={} opaque_pushes={} dedupe_elems={} shared_clone_elems={}",
            g(&SF_EDGES),
            g(&SF_SHARED_INSERTS),
            g(&SF_OPAQUE_PUSHES),
            g(&SF_DEDUPE_ELEMS),
            g(&SF_SHARED_CLONE_ELEMS),
        );
        eprintln!(
            "[summaries-census]   side_facts pop: output_elems={} shared_moved_elems={} key_conflicts={} (a conflict = one uncertainty_key, two DIFFERENT records)",
            g(&SF_OUTPUT_ELEMS),
            g(&SF_SHARED_MOVED_ELEMS),
            g(&SF_KEY_CONFLICTS),
        );
        eprintln!(
            "[summaries-census]   field_index entries={}",
            g(&FIELD_INDEX_ENTRIES),
        );
        eprintln!(
            "[summaries-census]   dispatch: publishers={} nonempty_body={} (expected 0)",
            g(&DISPATCH_PUBLISHERS),
            g(&DISPATCH_NONEMPTY_BODY),
        );
        eprintln!(
            "[summaries-census]   dispatch: bindings_per_param 1={} 2={} 3={} 4={} >4={} max={}",
            g(&BINDINGS[0]),
            g(&BINDINGS[1]),
            g(&BINDINGS[2]),
            g(&BINDINGS[3]),
            g(&BINDINGS[4]),
            g(&BINDINGS_MAX),
        );
        eprintln!(
            "[summaries-census]   dispatch: params exact_walker={} exact_fixed_roles={} unseen_opaque={} unseen_too_many={} isolated_path_opaque={}",
            g(&PATH_EXACT_WALKER),
            g(&PATH_EXACT_FIXED),
            g(&PATH_UNSEEN_OPAQUE),
            g(&PATH_UNSEEN_TOO_MANY),
            g(&PATH_ISOLATED),
        );
        eprintln!(
            "[summaries-census]   dispatch: sequences total={} max_per_walk={}",
            g(&SEQUENCES),
            g(&SEQUENCES_MAX),
        );
        eprintln!(
            "[summaries-census]   dispatch: roles_rounds={} in recursive_sccs={}",
            g(&DISPATCH_SCC_ROUNDS),
            g(&DISPATCH_SCCS),
        );
        eprintln!(
            "[summaries-census]   dispatch: mixed_readings={}",
            g(&MIXED_READINGS),
        );
    }
}

// ---------------------------------------------------------------------------
// Op classification (ports src/engine/op-classification.ts).
// ---------------------------------------------------------------------------

/// ENG-479: the one class table (`op_classification`), so a new write (the
/// link family, `Truncate`) touches the database here too.
fn is_db_touching(op: &str) -> bool {
    use crate::engine::l5::op_classification::{classify_op, is_db_touching_class};
    is_db_touching_class(classify_op(op))
}

/// ENG-679: whether [`base_intraprocedural_summary`] gives `routine` at least
/// one db effect: a readable body with an operation that reads a FlowField's
/// tables or touches the database (the two pushes of its loop).
pub(crate) fn has_direct_db_effect(routine: &ModelRoutine) -> bool {
    routine.body_available
        && !routine.parse_incomplete
        && routine
            .effect_operations()
            .any(|op| !op.flow_field_reads.is_empty() || is_db_touching(&op.op))
}

// ---------------------------------------------------------------------------
// Base intraprocedural summary (ports baseIntraproceduralSummaryCtx).
// ---------------------------------------------------------------------------

/// Build a routine's summary from its OWN intraprocedural features only — no
/// callee composition. Mirrors al-sem `baseIntraproceduralSummaryCtx`.
pub fn base_intraprocedural_summary(
    routine: &ModelRoutine,
    _routines_by_id: &HashMap<String, &ModelRoutine>,
    fields: &FieldIndex,
) -> RoutineSummary {
    let parameter_roles = compute_record_roles(routine, fields);

    // Opaque (.app symbol, no body). #22: the empty `db_effects` means "not
    // seen", not "proven not to write" — the `opaque-body` self-uncertainty
    // says so, exactly as `parse-incomplete` does for a body we cannot read.
    // It propagates to every ancestor like `parse-incomplete`.
    if !routine.body_available {
        return RoutineSummary {
            routine_id: routine.id.clone(),
            db_effects: Vec::new(),
            in_recursive_cycle: false,
            has_unresolved_calls: true,
            uncertainties: vec![Uncertainty {
                kind: "opaque-body".to_string(),
                callsite_id: None,
                operation_id: None,
                routine_id: Some(routine.id.clone()),
                interface_name: None,
            }],
            parameter_roles,
        };
    }

    // Parse-incomplete — body present but unparseable.
    if routine.parse_incomplete {
        return RoutineSummary {
            routine_id: routine.id.clone(),
            db_effects: Vec::new(),
            in_recursive_cycle: false,
            has_unresolved_calls: true,
            uncertainties: vec![Uncertainty {
                kind: "parse-incomplete".to_string(),
                callsite_id: None,
                operation_id: None,
                routine_id: Some(routine.id.clone()),
                interface_name: None,
            }],
            parameter_roles,
        };
    }

    // Body available + parsed — derive direct facts from the operation stream.
    let mut db_effects: Vec<DbEffect> = Vec::new();
    // The record operations and the `FieldRef` operations (engine limits B5).
    for op in routine.effect_operations() {
        // Engine limits B5: the FlowField destination tables this operation
        // reads (`program::model::flow_fields`), each a `CalcFields` read of
        // that table at this operation, its temp state the table's own.
        for ffr in &op.flow_field_reads {
            let table_id = ffr.effect_table_id().to_string();
            let temp_state = TempState::Known(ffr.temporary());
            let effect_key = effect_key_of("CalcFields", &table_id, &op.id, &temp_state.to_kind());
            db_effects.push(DbEffect {
                effect_key,
                operation_id: op.id.clone(),
                op: "CalcFields".to_string(),
                table_id,
                record_variable_id: None,
                temp_state,
                via: "direct".to_string(),
            });
        }
        if !is_db_touching(&op.op) {
            continue;
        }
        let table_id = op.table_id.clone().unwrap_or_else(|| "unknown".to_string());
        let temp_state = op
            .temp_state
            .get(routine)
            .map(TempState::from_p)
            .unwrap_or(TempState::Unknown);
        let temp_kind = temp_state.to_kind();
        let effect_key = effect_key_of(&op.op, &table_id, &op.id, &temp_kind);
        db_effects.push(DbEffect {
            effect_key,
            operation_id: op.id.clone(),
            op: op.op.clone(),
            table_id,
            record_variable_id: op.record_variable_id.clone(),
            temp_state,
            via: "direct".to_string(),
        });
    }

    // Sort by effect_key for determinism (matches al-sem sort).
    db_effects.sort_by(|a, b| a.effect_key.cmp(&b.effect_key));
    // A FlowField over the record's own table (`CalcFields` of a persistent
    // record) gives the host read's key once more: keep one. Every other key
    // is unique (one per operation id). The solve's effect store merges equal
    // keys too, so the CLI answers do not show the duplicate; detectors that
    // read a base summary directly would count it twice.
    db_effects.dedup_by(|a, b| a.effect_key == b.effect_key);

    RoutineSummary {
        routine_id: routine.id.clone(),
        db_effects,
        in_recursive_cycle: false,
        has_unresolved_calls: false,
        uncertainties: Vec::new(),
        parameter_roles,
    }
}

/// Compute RecordRoleSummary per record parameter. Mirrors al-sem
/// `computeRecordRolesCtx`. Path-aware facts (requiresLoadedAtEntry etc.) are
/// populated as "unknown" here; [`compose_roles_only`] overwrites them with the
/// flat-walker facts (which need the current fixpoint `lookup`) — the role the
/// retired `compose_routine` played in the pre-`b4181d8` tree.
fn compute_record_roles(routine: &ModelRoutine, fields: &FieldIndex) -> Vec<RecordRoleSummary> {
    let mut out: Vec<RecordRoleSummary> = Vec::new();
    for param in &routine.parameters {
        if !param.is_record {
            continue;
        }
        let rec_var = routine
            .record_variables
            .iter()
            .find(|rv| rv.is_parameter && rv.parameter_index == Some(param.index));
        let rec_var = match rec_var {
            Some(rv) => rv,
            None => continue,
        };
        let table_id = rec_var
            .table_id
            .as_deref()
            .map_or_else(|| "unknown".to_string(), str::to_string);

        let mut reads_fields: Vec<String> = Vec::new();
        let mut writes_fields: Vec<String> = Vec::new();
        let mut may_reset_filters = false;
        let mut may_change_load_fields = false;
        let mut may_assign_record = false;
        let mut loads_from_db_param = EffectPresence::No;
        let mut initialises_param = EffectPresence::No;
        let mut persists_current_record = EffectPresence::No;
        let mut set_based_db_writes = EffectPresence::No;
        let mut validates_param = EffectPresence::No;
        let mut copies_into_param = EffectPresence::No;
        let mut resets_filters_on_param = EffectPresence::No;

        let rec_var_name_lc = rec_var.name.fold_identifier();

        // Field accesses — readsFields.
        for fa in &routine.field_accesses {
            if fa.record_variable_name.fold_identifier() != rec_var_name_lc {
                continue;
            }
            // ENG-1201: a read and a write differ on purpose. `P.X` read may be a call of a procedure
            // `X`, so such a name is no read of a field; what `Validate` names below is a field always.
            if let Some(f) = resolve_field(&table_id, &fa.field_name, fields)
                && !f.or_procedure
            {
                reads_fields.push(f.id.clone());
            }
        }

        // Record operations — may-fact bootstrap.
        for op in &routine.record_operations {
            if op.record_variable_name.fold_identifier() != rec_var_name_lc {
                continue;
            }
            if op.op == "Validate"
                && let Some(args) = &op.field_arguments
            {
                for arg in args {
                    if let Some(f) = resolve_field(&table_id, arg, fields) {
                        writes_fields.push(f.id.clone());
                    }
                }
            }
            if op.op == "Reset" || op.op == "Copy" {
                may_reset_filters = true;
            }
            if op.op == "SetLoadFields" || op.op == "AddLoadFields" || op.op == "Reset" {
                may_change_load_fields = true;
            }
            let role = crate::engine::record_state::l4_role(&op.op);
            if role == "copiesInto" {
                may_assign_record = true;
            }
            match role {
                "loadsFromDb" => loads_from_db_param = EffectPresence::Yes,
                "initialises" => initialises_param = EffectPresence::Yes,
                "persistsCurrent" => persists_current_record = EffectPresence::Yes,
                "setBasedWrite" => set_based_db_writes = EffectPresence::Yes,
                "validates" => validates_param = EffectPresence::Yes,
                "copiesInto" => copies_into_param = EffectPresence::Yes,
                "resetsFilter" => resets_filters_on_param = EffectPresence::Yes,
                _ => {}
            }
        }

        let may_use_record_ref = param.type_text.fold_identifier().contains("recordref")
            || param.type_text.fold_identifier().contains("fieldref")
            || param.type_text.fold_identifier().contains("variant");

        let (reads_fields_fl, writes_fields_fl) = if may_use_record_ref {
            (FieldList::Unknown, FieldList::Unknown)
        } else {
            let rf: Vec<String> = reads_fields
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let wf: Vec<String> = writes_fields
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            (FieldList::Known(rf), FieldList::Known(wf))
        };

        let mutates_param = join_presence(
            join_presence(persists_current_record, validates_param),
            copies_into_param,
        );

        out.push(RecordRoleSummary {
            parameter_index: param.index,
            table_id,
            reads_fields: reads_fields_fl,
            writes_fields: writes_fields_fl,
            may_reset_filters,
            may_change_load_fields,
            may_assign_record,
            may_use_record_ref,
            // Path-aware entry-req + exit-effect facts are "unknown" until
            // `compose_roles_only` runs the flat walker with the current lookup.
            requires_loaded_at_entry: EffectPresence::Unknown,
            required_loaded_fields_at_entry: FieldList::Unknown,
            mutates_before_load: EffectPresence::Unknown,
            persists_current_record,
            set_based_db_writes,
            validates_param,
            copies_into_param,
            resets_filters_on_param,
            dirty_at_exit: EffectPresence::Unknown,
            current_loaded_fields_at_exit: FieldList::Unknown,
            mutates_param,
            loads_from_db_param,
            initialises_param,
        });
    }
    out.sort_by_key(|r| r.parameter_index);
    out
}

/// A field-resolution index: `(internal tableId, lowercased field name) →
/// internal FieldId`. Built once per workspace from the resolved tables (and
/// their merged extension fields). Mirrors the case-insensitive
/// `resolveField` lookup al-sem performs against `ctx.tableById` in
/// `src/engine/summary-engine.ts`.
pub type FieldIndex = HashMap<(String, String), IndexedField>;

/// A field of the [`FieldIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedField {
    pub id: String,
    /// [`crate::program::model::workspace::PossibleField::or_procedure`]; never for a table's own.
    pub or_procedure: bool,
}

/// Resolve a field name to its internal FieldId by table, case-insensitively.
/// Mirrors al-sem `resolveField` (summary-engine.ts):
///   `table?.fields.find(f => f.name.toLowerCase() === fieldName.toLowerCase())?.id`.
/// Returns None when the table is unresolved (`"unknown"`) or the field is not
/// found on the table.
fn resolve_field<'a>(
    table_id: &str,
    field_name: &str,
    fields: &'a FieldIndex,
) -> Option<&'a IndexedField> {
    if table_id == "unknown" {
        return None;
    }
    fields.get(&(table_id.to_string(), field_name.fold_identifier()))
}

/// Compute ONLY a routine's `parameter_roles` — the cross-call exit-effect
/// composition (§c1b) plus the branch-aware `walk_param` path analysis
/// (§c1a/§c1b). This is the roles slice that the roles-only fixpoint
/// ([`run_one_scc_roles`]) folds — extracted from the retired full Jacobi
/// transfer function so the v2 role harvest reproduces its byte-for-byte output
/// (now pinned to the frozen baseline).
///
/// **db_effects-INDEPENDENT by construction.** The seed is `base_roles`; the
/// cross-call fold reads only callee `parameter_roles`; and
/// `cfg_walker::walk_param` reads only callee `parameter_roles` (verified:
/// `cfg_walker.rs` contains ZERO `db_effects` references). This function
/// therefore never constructs a `db_effects_by_key` set — dropping that fold
/// from the v2 role harvest (so the ~729s db_effects Jacobi no longer runs there)
/// is exactly Task 8b's perf win.
///
/// `snapshot` is the FROZEN prior-pass map (JACOBI reads go here); `final_map` is
/// the settled summaries for already-processed SCCs. Callee `parameter_roles` are
/// read via `snapshot.get(id).or_else(|| final_map.get(id))`.
#[allow(clippy::too_many_arguments)]
fn compose_roles_only(
    routine: &ModelRoutine,
    sites: &[&PCallSite],
    base_roles: &[RecordRoleSummary],
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    graph: &PrimaryGraph,
    body_avail_by_id: &HashMap<String, bool>,
    dispatch: &[ParamDispatch],
) -> Vec<RecordRoleSummary> {
    // For non-recursive SCCs `snapshot` is empty; reads fall through to `final_map`.
    let lookup =
        |id: &str| -> Option<&RoutineSummary> { snapshot.get(id).or_else(|| final_map.get(id)) };

    // Deep-copy the base parameterRoles so we can mutate them independently.
    let mut parameter_roles: Vec<RecordRoleSummary> = base_roles.iter().map(clone_role).collect();

    // Cross-call exit-effect composition (spec §(c1b)).
    // `binding_resolution` and `callee_parameter_is_var` live in the upgraded-
    // bindings side table (from the call resolver), NOT on PCallArgumentBinding.
    // `sites`: the routine's call sites, or its id's owned sites when the id is
    // collided (#160 step 11b §4.6).
    for cs in sites {
        // The site's resolved callee and its upgraded bindings, both from one
        // row, through `site_pick` (#160 step 11b §4.6).
        let pick = projection::site_pick(graph, &routine.id, &cs.id, upgraded_bindings);
        let (upgraded, callee) = (pick.bindings, pick.callee);

        for (arg_idx, binding) in cs.argument_bindings.iter().enumerate() {
            // Get the upgraded state for this binding position.
            let upgraded_b = upgraded.and_then(|ub| ub.get(arg_idx));

            // Only proceed if the binding is resolved.
            let resolution = upgraded_b
                .map(|ub| ub.binding_resolution.as_str())
                .unwrap_or("unresolved-callee");
            if resolution != "resolved" {
                continue;
            }
            let source_param_idx = match binding.source_parameter_index {
                Some(i) => i,
                None => continue,
            };
            if binding.caller_source_parameter_is_var != Some(true) {
                continue;
            }
            let callee_param_is_var = upgraded_b
                .map(|ub| ub.callee_parameter_is_var)
                .unwrap_or(false);
            if !callee_param_is_var {
                continue;
            }

            let callee_id = match callee {
                Some(id) => id,
                None => continue,
            };
            let callee_summary = lookup(callee_id);
            // FIX 2: the opaque guard takes the "unknown" branch on ANY of the three
            // al-sem reasons (summary-runner.ts:267-270): no callee summary/role, OR
            // `callee.bodyAvailable === false`. A bodyless callee carries a role with
            // all-`No` facts; without this guard we would join "no" (an unsound flip).
            let callee_body_available = body_avail_by_id.get(callee_id).copied().unwrap_or(false);
            let callee_role = callee_summary.and_then(|s| {
                s.parameter_roles
                    .iter()
                    .find(|r| r.parameter_index == binding.parameter_index)
            });
            let opaque =
                callee_summary.is_none() || callee_role.is_none() || !callee_body_available;

            let p = parameter_roles
                .iter_mut()
                .find(|r| r.parameter_index == source_param_idx);
            let p = match p {
                Some(p) => p,
                None => continue,
            };
            fold_callee_presence(p, if opaque { None } else { callee_role }, false);
        }
    }

    // The event dispatch (#107 Design 3): the subscribers' presence facts.
    fold_dispatch_presence(
        &mut parameter_roles,
        dispatch,
        snapshot,
        final_map,
        body_avail_by_id,
    );

    // Path-aware entry-requirement + exit-effect composition (spec §(c1a)/(c1b)).
    // Mirrors al-sem summary-runner.ts lines 310-325: after cross-call c1b, run
    // the BRANCH-AWARE walker (`cfg_walker::walk_param`, the port of `walkRoutine`
    // → `walkCFG`) with the current JACOBI `lookup` so callee summaries are from
    // the current iteration. The walker overwrites the "unknown" entry-req +
    // exit-effect placeholders from the base summary with PATH-PROVEN facts:
    // a Validate/Modify/field-access INSIDE a conditional yields a branch-joined
    // (often "unknown") result, not the straight-line "yes"/"no".
    // Only runs when the body is available + parsed (opaque/parse-incomplete stay
    // "unknown" as set by the base summary).
    if routine.body_available && !routine.parse_incomplete {
        // Built ONCE per routine, not once per parameter: the op/call/fa index is
        // identical across every parameter's walk of the SAME routine.
        let walk_indexes = crate::engine::l4::cfg_walker::build_indexes(routine);
        for param_role in &mut parameter_roles {
            let rec_var = routine.record_variables.iter().find(|rv| {
                rv.is_parameter && rv.parameter_index == Some(param_role.parameter_index)
            });
            let (rec_var_name_lc, rec_var_id) = match rec_var {
                Some(rv) => (rv.name.fold_identifier(), Some(rv.id.as_str())),
                None => continue,
            };
            let f = crate::engine::l4::cfg_walker::walk_param(
                routine,
                &rec_var_name_lc,
                rec_var_id,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                &walk_indexes,
                dispatch
                    .iter()
                    .find(|d| d.param_index == param_role.parameter_index),
            );
            param_role.requires_loaded_at_entry = f.requires_loaded_at_entry;
            param_role.mutates_before_load = f.mutates_before_load;
            param_role.dirty_at_exit = f.dirty_at_exit;
            param_role.current_loaded_fields_at_exit = f.current_loaded_fields_at_exit;
            param_role.required_loaded_fields_at_entry = f.required_loaded_fields_at_entry;
        }
    }

    parameter_roles
}

/// The c1b fold of one callee's presence facts into the caller's role `p`
/// (`None` = an opaque callee: every fact joins `unknown`). `optional` (a
/// subscriber that may not run, #107 Design 3): the callee's load trio goes
/// through [`optional_load`] first, so it neither gains nor destroys a load.
/// Every MAY fact, `mutates_param` included, joins the UNMASKED callee value.
fn fold_callee_presence(
    p: &mut RecordRoleSummary,
    callee_role: Option<&RecordRoleSummary>,
    optional: bool,
) {
    let callee_mutates = match callee_role {
        None => {
            p.persists_current_record =
                join_presence(p.persists_current_record, EffectPresence::Unknown);
            p.set_based_db_writes = join_presence(p.set_based_db_writes, EffectPresence::Unknown);
            p.validates_param = join_presence(p.validates_param, EffectPresence::Unknown);
            p.copies_into_param = join_presence(p.copies_into_param, EffectPresence::Unknown);
            p.resets_filters_on_param =
                join_presence(p.resets_filters_on_param, EffectPresence::Unknown);
            p.loads_from_db_param = join_presence(p.loads_from_db_param, EffectPresence::Unknown);
            p.initialises_param = join_presence(p.initialises_param, EffectPresence::Unknown);
            // `derived` below already joins `unknown` from the facts above.
            EffectPresence::No
        }
        Some(cr) => {
            let trio = |v: EffectPresence| if optional { optional_load(v) } else { v };
            p.persists_current_record =
                join_presence(p.persists_current_record, cr.persists_current_record);
            p.set_based_db_writes = join_presence(p.set_based_db_writes, cr.set_based_db_writes);
            p.validates_param = join_presence(p.validates_param, cr.validates_param);
            p.copies_into_param = join_presence(p.copies_into_param, trio(cr.copies_into_param));
            p.resets_filters_on_param =
                join_presence(p.resets_filters_on_param, cr.resets_filters_on_param);
            // A helper that loads its `var` record loads the forwarder's too.
            // A MAY fact (loads on some path), but its readers take it as MUST
            // ("loaded after the call"): the walker's c1b (entry requirements,
            // read by d40 and d42) and d39 (a load point resets the dirt, via
            // `record_load_points`). That is lenient for all of them: it can
            // only drop an entry requirement or a d39 finding, never invent one.
            p.loads_from_db_param =
                join_presence(p.loads_from_db_param, trio(cr.loads_from_db_param));
            p.initialises_param = join_presence(p.initialises_param, trio(cr.initialises_param));
            // Unmasked: every role's `mutates_param` covers its own copies.
            cr.mutates_param
        }
    };
    // Accumulate across call sites (a join, so independent of call order)
    // instead of recomputing per binding. For every callee today
    // `cr.mutates_param` equals the derivation over facts already joined
    // into `p`, so no call site moves; it carries an unmasked mutation
    // through forwarders (#107 Design 3, R3-1).
    let derived = join_presence(
        join_presence(p.persists_current_record, p.validates_param),
        p.copies_into_param,
    );
    p.mutates_param = join_presence(join_presence(p.mutates_param, derived), callee_mutates);
}

/// Fold an event publisher's dispatch into its roles (#107 Design 3): only for
/// a `var` publisher parameter. An unseen dispatch is ONE opaque fold; an exact
/// one folds each `var` subscriber parameter's role, or `None` for the c1b
/// opaque reasons (no summary, no role for `q`, no body).
fn fold_dispatch_presence(
    roles: &mut [RecordRoleSummary],
    dispatch: &[ParamDispatch],
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    body_avail_by_id: &HashMap<String, bool>,
) {
    for d in dispatch.iter().filter(|d| d.caller_is_var) {
        let Some(p) = roles
            .iter_mut()
            .find(|r| r.parameter_index == d.param_index)
        else {
            continue;
        };
        match &d.kind {
            DispatchKind::Unseen { .. } => fold_callee_presence(p, None, false),
            DispatchKind::Exact(bindings) => {
                for b in bindings.iter().filter(|b| b.callee_is_var) {
                    let role = snapshot
                        .get(&b.subscriber)
                        .or_else(|| final_map.get(&b.subscriber))
                        .filter(|_| body_avail_by_id.get(&b.subscriber).copied() == Some(true))
                        .and_then(|s| s.parameter_roles.iter().find(|r| r.parameter_index == b.q));
                    fold_callee_presence(p, role, b.optional);
                }
            }
        }
    }
}

/// Substitute a callee effect's `ParameterDependent(callee_param_index)` temp
/// state through the caller's per-callsite argument binding (G5 / RV-7).
///
/// Resolution (all uncertainty → `Unknown`, which FIRES — the sound direction):
///   1. event-dispatch edge (no `callsite_id`) → `Unknown`.
///   2. edge kinds with no binding semantics modeled
///      (`codeunit-run | report-run | page-run | dynamic`) → `Unknown`.
///      Only `direct | method | interface | implicit-trigger` carry usable bindings. An
///      `implicit-trigger` edge binds only the trigger's receiver `Rec`
///      (`RECEIVER_PARAM_INDEX`), to the firing record operation's own temp state
///      ([`trigger_receiver_temp_state`], #96); steps 3-4 are for call sites.
///   3. no binding whose `parameter_index == callee_param_index` → `Unknown`.
///   4. apply the SUBSTITUTION TABLE on the binding's `source_temp_state`:
///
/// ```text
/// Some(Known(true))  → Known(true)
/// Some(Known(false)) → Known(false)
/// Some(PD(j))        → PD(j)   (RE-SYMBOLIZE upward — TASK 8 / RV-7)
/// Some(Unknown)      → Unknown
/// None               → Unknown
/// ```
///
/// SOUNDNESS: only NARROWS symbolic → binding-derived, or RE-SYMBOLIZES a
/// forwarded caller param's PD to the caller's own param index (propagating the
/// symbolic dependency, never inventing it); never yields `Known(true)` unless
/// the binding source is itself `Known(true)`. A PD chasing itself around a
/// recursive cycle stays PD (monotone) and the fixed point converges.
///
/// `pub(crate)` (not module-private): `db_effect_solver::solve_pd_reachability`
/// is its only caller now (three call sites, ALL in `db_effect_solver.rs` —
/// this module itself has zero), which walks THIS per-edge transition as a
/// semi-naive product-graph reachability worklist in place of the retired
/// `compose_routine`'s JACOBI fold. Carried over unchanged from that retired
/// fold so the closed-form solver matches the old PD semantics exactly
/// (l4-summary-fixpoint-redesign Task 4); `pub(crate)` exists solely for that
/// one cross-module caller, not because two solvers share it — moving this
/// function to sit next to its only caller is a reasonable follow-up, out of
/// scope here.
///
/// An `event-dispatch` edge (publisher -> subscriber) carries the subscriber's
/// parameter into the PUBLISHER's frame by name ([`event_param_temp_state`],
/// engine-switch S8); `callee` is the subscriber.
pub(crate) fn substitute_pd_temp_state(
    edge: &super::combined_graph::CombinedEdge,
    callee_param_index: u32,
    routine: &ModelRoutine,
    callee: Option<&ModelRoutine>,
) -> TempState {
    if edge.kind == "event-dispatch" {
        return match callee {
            Some(subscriber) => event_param_temp_state(routine, subscriber, callee_param_index),
            None => TempState::Unknown,
        };
    }
    if edge.kind == "table-event" {
        return match &edge.operation_id {
            Some(op) => table_event_param_temp_state(routine, op, callee, callee_param_index),
            None => TempState::Unknown,
        };
    }
    // (1) any other to-less edge: no caller-frame binding.
    let cs_id = match &edge.callsite_id {
        Some(id) => id,
        None => return TempState::Unknown,
    };
    // (2) only binding-carrying edge kinds substitute. This is intentionally a
    // POSITIVE allowlist: only `direct | method | interface | implicit-trigger` carry usable
    // bindings (an implementation has the interface's parameters in their places); ANY other
    // kind — including future edge kinds — falls to Unknown (sound = fires). event-dispatch is
    // already excluded by the `callsite_id: None` guard above.
    if !matches!(
        edge.kind.as_str(),
        "direct" | "method" | "interface" | "implicit-trigger"
    ) {
        return TempState::Unknown;
    }
    if edge.kind == "implicit-trigger" {
        return trigger_receiver_temp_state(routine, cs_id, callee_param_index);
    }
    pd_temp_state_at_callsite(routine, cs_id, callee_param_index)
}

/// The temp state an `implicit-trigger` edge hands to the trigger's parameter
/// `callee_param_index` (#96). A table (extension) trigger's only bindable
/// "parameter" is its implicit `Rec`, `ParameterDependent(RECEIVER_PARAM_INDEX)`,
/// and the record it runs on is the receiver of the record operation that fires
/// it: `op_id` (a trigger edge's `callsite_id` is that op's id). So the receiver
/// binds to that op's own temp state in the caller's frame: `Known(b)` stays
/// `Known(b)`, the caller's own `PD(j)` stays `PD(j)` (re-symbolized upward, as a
/// call-site binding), anything else is `Unknown`. Any other index, or an op not
/// found, is `Unknown` (sound = fires).
pub(crate) fn trigger_receiver_temp_state(
    routine: &ModelRoutine,
    op_id: &str,
    callee_param_index: u32,
) -> TempState {
    if callee_param_index != crate::program::body::features::RECEIVER_PARAM_INDEX {
        return TempState::Unknown;
    }
    record_op_by_id(routine, op_id)
        .and_then(|op| op.temp_state.get(routine))
        .map_or(TempState::Unknown, TempState::from_p)
}

/// The temp state a `table-event` edge (F1) hands to the subscriber's parameter
/// `callee_param_index`. A platform table event passes the record the
/// operation `op_id` works on as the subscriber's `Rec` (and, for Modify,
/// Rename and Validate, its earlier version as `xRec`, a record of the same
/// table and the same temporariness), so each RECORD parameter binds to that
/// op's own temp state in the caller's frame, as an implicit trigger's `Rec`
/// does ([`trigger_receiver_temp_state`]). A non-record parameter
/// (`RunTrigger`, `CurrFieldNo`), an unknown subscriber or an op not found is
/// `Unknown` (sound = fires).
pub(crate) fn table_event_param_temp_state(
    routine: &ModelRoutine,
    op_id: &str,
    subscriber: Option<&ModelRoutine>,
    callee_param_index: u32,
) -> TempState {
    let is_record = subscriber.is_some_and(|s| {
        s.parameters
            .iter()
            .any(|p| p.index == callee_param_index && p.is_record)
    });
    if !is_record {
        return TempState::Unknown;
    }
    record_op_by_id(routine, op_id)
        .and_then(|op| op.temp_state.get(routine))
        .map_or(TempState::Unknown, TempState::from_p)
}

/// `routine`'s record operation `op_id`. It runs in the PD solve's hot loop
/// through [`trigger_receiver_temp_state`], so it avoids a scan from the start.
/// The body walk mints op ids `{routine}/op{N}` in walk order, and only a
/// `Commit` or `Error` call advances `N` without adding a record operation, so
/// op `N` sits at index `N` less the `Commit`/`Error` calls before it. The search
/// starts at index `N` and walks down, so a hit costs one step per such call
/// before the op, not a constant. An id that does not parse, or a miss, falls
/// back to a full scan, so the answer never depends on that numbering. A real
/// per-routine index would make it constant; not built, since the walk-back is
/// short on real code and an index costs memory per routine.
fn record_op_by_id<'r>(
    routine: &'r ModelRoutine,
    op_id: &str,
) -> Option<&'r crate::program::model::workspace::ModelRecordOperation> {
    let ops = &routine.record_operations;
    let hi = op_id
        .rsplit_once("/op")
        .and_then(|(_, n)| n.parse::<usize>().ok())
        .map_or(0, |n| ops.len().min(n.saturating_add(1)));
    ops[..hi]
        .iter()
        .rev()
        .find(|op| op.id == op_id)
        .or_else(|| ops.iter().find(|op| op.id == op_id))
}

/// The publisher parameter an event subscriber's parameter `sub_param` binds to:
/// AL binds by NAME, case-insensitively, quotes ignored; a subscriber may
/// declare any subset. `None`: the subscriber has no parameter `sub_param`, or
/// no publisher parameter has its name. The ONE subscriber-to-publisher
/// parameter mapping (#107 Design 1).
pub(crate) fn event_publisher_param<'p>(
    publisher: &'p ModelRoutine,
    subscriber: &ModelRoutine,
    sub_param: u32,
) -> Option<&'p ModelParameter> {
    let name = subscriber
        .parameters
        .iter()
        .find(|p| p.index == sub_param)?
        .name
        .as_str();
    publisher
        .parameters
        .iter()
        .find(|p| event_param_names_match(&p.name, name))
}

/// The temp state an event subscriber's parameter `sub_param` has in its
/// PUBLISHER's frame. The publisher parameter it binds to
/// ([`event_publisher_param`]) decides: its own record-variable temp state
/// (`var`, `temporary` or not -> `ParameterDependent(i)`, resolved further at
/// the raiser's call site; by value, the keyword decides). No same-named record
/// parameter -> `Unknown`.
pub(crate) fn event_param_temp_state(
    publisher: &ModelRoutine,
    subscriber: &ModelRoutine,
    sub_param: u32,
) -> TempState {
    let Some(pp) = event_publisher_param(publisher, subscriber, sub_param) else {
        return TempState::Unknown;
    };
    publisher
        .record_variables
        .iter()
        .find(|rv| rv.is_parameter && rv.parameter_index == Some(pp.index))
        .map_or(TempState::Unknown, |rv| TempState::from_p(&rv.temp_state))
}

/// Steps (3)-(4) of [`substitute_pd_temp_state`], without the edge-kind gate:
/// the temp state the caller's `routine` hands to callee parameter
/// `callee_param_index` at its call site `cs_id`. The capability cone
/// (`capability_cone.rs`) applies the same substitution at its own call edges,
/// behind its own edge-kind allowlist.
pub(crate) fn pd_temp_state_at_callsite(
    routine: &ModelRoutine,
    cs_id: &str,
    callee_param_index: u32,
) -> TempState {
    // Find THIS edge's callsite among the caller's call sites.
    let cs = match routine.call_sites.iter().find(|cs| cs.id == cs_id) {
        Some(cs) => cs,
        None => return TempState::Unknown,
    };
    // (3) the binding for the callee param the PD refers to (the call's
    // receiver for a table method's `Rec`, `RECEIVER_PARAM_INDEX`).
    let source_temp_state = cs.source_temp_state_for(callee_param_index);
    // (4) substitution table over the binding's captured source temp state.
    //
    // A record-typed PARAMETER is present in the caller's
    // `enclosing_record_variables` at L2, so a forwarded-param arg's binding
    // ALREADY carries `source_temp_state` = that caller param's OWN temp_state
    // (verified — see `extract_record_variables` / `extract_argument_bindings`):
    //   by-var, `temporary` or not -> ParameterDependent(caller_param_index)
    //   by-value                   -> Known(whether it says `temporary`)
    //
    // TASK 8 (RV-7 binding gap): RE-SYMBOLIZE the PD case. When the caller
    // forwards its OWN by-var record param onward, the inherited
    // effect's tempness depends on the CALLER's param `j`, not a concrete var —
    // so it becomes `ParameterDependent(j)`, chaining the symbolic dependency
    // UPWARD instead of collapsing to Unknown. The substituted PD index is the
    // CALLER-frame index carried in `source_temp_state` (the binding already
    // re-anchored it from the callee frame to the caller frame at L2).
    //
    // SOUNDNESS: re-symbolizing PD->PD only PROPAGATES a symbolic dependency; it
    // never invents Known(true). A forwarded by-value `temporary` param yields Known(true)
    // ONLY because its source param IS Known(true). Around a recursive cycle a
    // PD chasing itself stays PD (monotone) and the fixed point converges — the
    // effect_key includes the PD index, so the state space stays finite.
    match source_temp_state {
        Some(ts) => match TempState::from_p(ts) {
            TempState::Known(v) => TempState::Known(v),
            // Caller's-own-param source (forwarded by-var param):
            // re-symbolize to the caller's own param index (chains upward).
            TempState::ParameterDependent(j) => TempState::ParameterDependent(j),
            // Genuinely unknown source → Unknown (conservative = fires).
            TempState::Unknown => TempState::Unknown,
        },
        // No captured source temp state (arg is not a record var/param the
        // caller declares — e.g. an implicit-rec or unresolved name): Unknown.
        None => TempState::Unknown,
    }
}

fn clone_role(r: &RecordRoleSummary) -> RecordRoleSummary {
    RecordRoleSummary {
        parameter_index: r.parameter_index,
        table_id: r.table_id.clone(),
        reads_fields: r.reads_fields.clone(),
        writes_fields: r.writes_fields.clone(),
        may_reset_filters: r.may_reset_filters,
        may_change_load_fields: r.may_change_load_fields,
        may_assign_record: r.may_assign_record,
        may_use_record_ref: r.may_use_record_ref,
        requires_loaded_at_entry: r.requires_loaded_at_entry,
        required_loaded_fields_at_entry: r.required_loaded_fields_at_entry.clone(),
        mutates_before_load: r.mutates_before_load,
        persists_current_record: r.persists_current_record,
        set_based_db_writes: r.set_based_db_writes,
        validates_param: r.validates_param,
        copies_into_param: r.copies_into_param,
        resets_filters_on_param: r.resets_filters_on_param,
        dirty_at_exit: r.dirty_at_exit,
        current_loaded_fields_at_exit: r.current_loaded_fields_at_exit.clone(),
        mutates_param: r.mutates_param,
        loads_from_db_param: r.loads_from_db_param,
        initialises_param: r.initialises_param,
    }
}

/// The role a reader treats as "cannot see" (#107 Design 5): every presence
/// fact `Unknown` and both loaded-field lists `Unknown`; identity and the
/// syntactic fields are kept.
fn opaque_role(r: &RecordRoleSummary) -> RecordRoleSummary {
    let u = EffectPresence::Unknown;
    RecordRoleSummary {
        requires_loaded_at_entry: u,
        required_loaded_fields_at_entry: FieldList::Unknown,
        mutates_before_load: u,
        persists_current_record: u,
        set_based_db_writes: u,
        validates_param: u,
        copies_into_param: u,
        resets_filters_on_param: u,
        dirty_at_exit: u,
        current_loaded_fields_at_exit: FieldList::Unknown,
        mutates_param: u,
        loads_from_db_param: u,
        initialises_param: u,
        ..clone_role(r)
    }
}

// ---------------------------------------------------------------------------
// compute_summaries_v2 — the new-solver seam (l4-summary-fixpoint-redesign).
// ---------------------------------------------------------------------------

/// The base (or leaf) summaries of ONE collided id's rows, in row order, made
/// one (#160 step 11b §4.6, #13 / R2b): `db_effects` and `uncertainties` are
/// full-value unions (by today's key, `effect_key` / `uncertainty_key`, then
/// the full value), the two flags are
/// OR-ed, and `parameter_roles` are class P: the LAST row's, never a union (a
/// reader takes ONE record per parameter index).
pub(crate) fn union_summaries(rows: Vec<RoutineSummary>) -> RoutineSummary {
    let mut db_effects = Vec::new();
    let mut uncertainties = Vec::new();
    let (mut in_cycle, mut unresolved) = (false, false);
    let mut last = None;
    for s in rows {
        db_effects.push(s.db_effects);
        uncertainties.push(s.uncertainties);
        in_cycle |= s.in_recursive_cycle;
        unresolved |= s.has_unresolved_calls;
        last = Some((s.routine_id, s.parameter_roles));
    }
    let (routine_id, parameter_roles) = last.expect("a collided id has rows");
    RoutineSummary {
        routine_id,
        db_effects: projection::union_by_value(db_effects, |e| e.effect_key.clone()),
        in_recursive_cycle: in_cycle,
        has_unresolved_calls: unresolved,
        uncertainties: projection::union_by_value(uncertainties, super::summary::uncertainty_key),
        parameter_roles,
    }
}

/// The v2 db-effect solver core (the ONLY summary path since the old Jacobi
/// solver was retired). Computes `db_effects` / `uncertainties` /
/// `has_unresolved_calls` via the closed-form `db_effect_solver` (effective-SCC
/// re-decomposition + PD reachability + closed-form union + via + side-facts),
/// and `parameter_roles` via the roles-ONLY fixpoint [`run_one_scc_roles`].
/// `in_recursive_cycle` is `scc_entry.recursive` (`true` for every member of a
/// recursive Tarjan SCC). The two are assembled into one `RoutineSummary` per
/// routine.
///
/// REGRESSION ANCHOR: the result is pinned byte-for-byte (over the complete
/// `RoutineSummary`) to the FROZEN complete-internal baseline in
/// `tests/l4-summary-baseline/` — captured from this solver at parity with the
/// old Jacobi solver before that solver was deleted (see
/// `tests/l4_summary_differential.rs`).
///
/// ⟨Task A2⟩ This is the REAL v2 core (spec Part A Step 2 — "v2 returns the
/// bundle"): it returns the workspace-complete [`SummaryBundle`] (the compact
/// db-effect rows) ALONGSIDE the settled map and any summarize-stage
/// `SummarizeDiagnostic` raised by the roles fixpoint's convergence backstop
/// (empty on every real SCC — roles converge). It is closed-form: there is no
/// per-pass trajectory to emit.
///
/// [`compute_summaries_v2_with_leaves_core`] is a THIN shim over this fn (see its
/// own doc): it drops the bundle after using it to rebuild `db_effects` from the
/// lazy view, returning the `(HashMap<String, RoutineSummary>,
/// Vec<SummarizeDiagnostic>)` shape every caller (incl. the no-leaves convenience
/// [`compute_summaries_v2`] and the differential harness) consumes.
///
/// ## Assembly discipline
///
/// ONE settled map (`v2_map`) is threaded through the reverse-topological SCC
/// walk, pre-seeded with the fixed leaves, and fed as the predecessor view to
/// BOTH [`run_one_scc_roles`] (which reads settled callee `parameter_roles`) and
/// `solve_scc_db_effects` (which reads settled successor `db_effects` /
/// `uncertainties`). For each Tarjan SCC, the roles fixpoint and the db-effect
/// solver BOTH read `v2_map` as their predecessor view (before it is updated with
/// this SCC), then this SCC's members are assembled member-by-member. ⟨Task A2⟩
/// A `SummaryBundleBuilder` is threaded `&mut` alongside `universe` through the
/// SAME per-SCC db-effect solve call and frozen into the returned
/// [`SummaryBundle`] once the loop completes — `v2_map`'s own feed-forward
/// (`settled`-successor reads) is UNCHANGED by this (see `effect_store.rs`'s
/// module doc for why materialized `Vec<DbEffect>` feed-forward survives
/// through A2).
///
/// `fixed_roles` (#70): routines solved for their db-effect ROWS, whose roles no
/// walker computes. Each keeps its base summary's parameter roles, as a fixed
/// leaf's: the five path-sensitive fields unknown, the body-local fields
/// (`persistsCurrentRecord`, `writesFields`, `validatesParam`, …) from its own
/// body. A dependency publisher among them also composes its event dispatch's
/// PRESENCE facts (#107 Design 6, `fold_dispatch_presence`); its path facts
/// stay unknown.
/// Empty everywhere but the cross-app solves: the base, the db-effect bundle and
/// the digest's transaction spans.
pub fn compute_summaries_v2_bundle_with_leaves(
    routines: &[ModelRoutine],
    graph: &PrimaryGraph,
    scc: &SccResult,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    fields: &FieldIndex,
    leaf_summaries: &HashMap<String, RoutineSummary>,
    fixed_roles: &HashSet<String>,
) -> (
    SummaryBundle,
    HashMap<String, RoutineSummary>,
    Vec<SummarizeDiagnostic>,
) {
    let inputs = V2Inputs {
        routines,
        graph,
        scc,
        upgraded_bindings,
        fields,
        leaf_summaries,
        fixed_roles,
    };
    let Ok((bundle, map, diagnostics, _)) = solve_v2(&inputs, None) else {
        unreachable!("a solve without control is never cancelled")
    };
    (bundle, map, diagnostics)
}

/// The v2 solve's inputs, as [`compute_summaries_v2_bundle_with_leaves`]
/// takes them one by one.
#[derive(Clone, Copy)]
pub(crate) struct V2Inputs<'a> {
    pub routines: &'a [ModelRoutine],
    pub graph: &'a PrimaryGraph,
    pub scc: &'a SccResult,
    pub upgraded_bindings: &'a HashMap<String, Vec<UpgradedBinding>>,
    pub fields: &'a FieldIndex,
    pub leaf_summaries: &'a HashMap<String, RoutineSummary>,
    pub fixed_roles: &'a HashSet<String>,
}

/// #222 §4.4: the incremental host's entry. With `control.reuse` `None` it
/// solves exactly as [`compute_summaries_v2_bundle_with_leaves`] (T0a); with
/// a baseline it seeds every SCC that §4.3 R2/R3 leave clean. It calls
/// `control.cancel` at the top of every SCC turn, and returns the new
/// [`SolveBaseline`] in its [`SolveOutcome`].
pub(crate) fn compute_summaries_v2_bundle_seeded(
    inputs: &V2Inputs<'_>,
    control: &L4Control<'_>,
) -> Result<SeededSolve, Cancelled> {
    let (bundle, map, diagnostics, outcome) = solve_v2(inputs, Some(control))?;
    let outcome = outcome.expect("a controlled solve reports its outcome");
    Ok((bundle, map, diagnostics, outcome))
}

/// A v2 solve's bundle, core map and diagnostics, plus `O`.
pub(crate) type SolvedV2<O> = (
    SummaryBundle,
    HashMap<String, RoutineSummary>,
    Vec<SummarizeDiagnostic>,
    O,
);

/// What [`compute_summaries_v2_bundle_seeded`] returns.
pub(crate) type SeededSolve = SolvedV2<SolveOutcome>;

/// The one v2 solve body. `control` is `None` on every command path, and
/// then nothing below differs from the pre-#222 solve.
fn solve_v2(
    inputs: &V2Inputs<'_>,
    control: Option<&L4Control<'_>>,
) -> Result<SolvedV2<Option<SolveOutcome>>, Cancelled> {
    let V2Inputs {
        routines,
        graph,
        scc,
        upgraded_bindings,
        fields,
        leaf_summaries,
        fixed_roles,
    } = *inputs;
    pt::counter_delta("build.summaries_v2", 1);
    // --- Scaffolding: mirrors what the retired `compute_summaries_with_leaves`
    // built (in the pre-`b4181d8` tree). ---
    summaries_census::add(&summaries_census::ROUTINES, routines.len() as u64);
    summaries_census::add(&summaries_census::SCCS, scc.sccs.len() as u64);

    // #160 step 11b §4.6: #13, every input per row, then the projection: the
    // routine row, body availability, dispatch and stable id are class P (the
    // LAST row); the base summary is the full-value union.
    let rows = projection::RowsOfId::build(routines);
    let owned_sites = projection::owned_sites(&rows, routines);
    let _t = summaries_census::start();
    let routines_by_id: HashMap<String, &ModelRoutine> =
        projection::last_per_id(&rows, routines.iter().map(Some).collect());
    // Engine limits B2: the row (`#if` arm) that holds an edge's site, for the
    // PD substitution's bindings.
    let arm_rows = projection::ArmRows::build(routines);
    summaries_census::add_since(&summaries_census::ROUTINES_BY_ID_NANOS, _t);

    let _t = summaries_census::start();
    let body_avail_by_id: HashMap<String, bool> = projection::last_per_id(
        &rows,
        routines.iter().map(|r| Some(r.body_available)).collect(),
    );
    summaries_census::add_since(&summaries_census::BODY_AVAIL_NANOS, _t);

    // Each event publisher's dispatch bindings (#107 Design 2), once per solve.
    let shared_events = shared_event_ids(graph);
    // Every row of an id owns every parameter index (one signature), so the
    // pick is the LAST row's dispatch, an empty one included (a bodyless last
    // row does not take an earlier row's); an empty pick is then absent.
    let mut dispatch_by_id: HashMap<String, Vec<ParamDispatch>> = projection::last_per_id(
        &rows,
        routines
            .iter()
            .map(|r| {
                let edges = graph.edges_by_from.get(&r.id)?;
                Some(dispatch_bindings(r, edges, &routines_by_id, &shared_events))
            })
            .collect(),
    );
    dispatch_by_id.retain(|_, d| !d.is_empty());
    summaries_census::dispatch_publishers(dispatch_by_id.iter().map(|(id, pds)| {
        let r = routines_by_id[id];
        (
            !r.record_operations.is_empty() || !r.call_sites.is_empty(),
            fixed_roles.contains(id),
            pds.as_slice(),
        )
    }));

    // Base intraprocedural summaries for NON-LEAF routines only (a leaf carries
    // its own summary; its EMPTY merged features must never overwrite it).
    let _t = summaries_census::start();
    let base_summaries: HashMap<String, RoutineSummary> = projection::merge_per_id(
        &rows,
        routines
            .iter()
            .map(|r| {
                (!leaf_summaries.contains_key(&r.id))
                    .then(|| base_intraprocedural_summary(r, &routines_by_id, fields))
            })
            .collect(),
        union_summaries,
    );
    summaries_census::add_since(&summaries_census::BASE_SUMMARIES_NANOS, _t);
    summaries_census::add(
        &summaries_census::BASE_SUMMARIES_BUILT,
        base_summaries.len() as u64,
    );

    let _t = summaries_census::start();
    let stable_map: HashMap<String, String> = projection::last_per_id(
        &rows,
        routines
            .iter()
            .map(|r| Some(r.stable_routine_id.clone()))
            .collect(),
    );
    drop(rows);
    summaries_census::add_since(&summaries_census::STABLE_MAP_NANOS, _t);

    // Task A1/A3: intern every workspace routine id once, up front, in the
    // CANONICAL `stable_routine_id`-sorted order (spec rev4) — so ascending
    // `SolveIx` is stable across repeated builds of the SAME workspace, not
    // merely self-consistent within one run. Covers every routine (leaf AND
    // non-leaf), the db-effect solver's per-member maps, AND — Task A3 — every
    // fixed-leaf id, INCLUDING retained cross-app dependency leaves that are
    // NOT in `routines` (`build_detector_context_cross_app` passes exactly
    // this). A leaf must be interned so the db-effect FEED-FORWARD can key its
    // row; a leaf outside `routines` has no `stable_routine_id` here, so its
    // own id is its canonical sort key (deterministic, and dedups against the
    // `routines` entry when the leaf is also a workspace routine).
    let _t = summaries_census::start();
    let routine_interner = RoutineInterner::build_canonical(
        routines
            .iter()
            .map(|r| (r.id.as_str(), r.stable_routine_id.as_str()))
            .chain(leaf_summaries.keys().map(|id| (id.as_str(), id.as_str()))),
    );
    summaries_census::add_since(&summaries_census::INTERNER_NANOS, _t);

    let _t = summaries_census::start();
    let mut uncertainty_edges_by_from: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, ue) in graph.uncertainty_edges.iter().enumerate() {
        uncertainty_edges_by_from
            .entry(ue.from.clone())
            .or_default()
            .push(i);
    }
    summaries_census::add_since(&summaries_census::UNC_EDGES_NANOS, _t);

    // A member is RECOMPUTED (contributes to an effective SCC) iff it is neither
    // a fixed leaf NOR missing from the workspace — the exact predicate the
    // retired `run_one_scc` used when it seeded `in_progress` from
    // `base_summaries`.
    let is_recomputed =
        |id: &str| -> bool { !leaf_summaries.contains_key(id) && routines_by_id.contains_key(id) };

    // ONE settled map — the assembled v2 output — fed forward as the predecessor
    // view to BOTH the roles fixpoint and the db-effect solver. v2's db_effects /
    // uncertainties / roles are byte-identical to the old solver's (Phase-1
    // parity), so feeding v2 forward equals the retired two-map design that fed
    // the old JACOBI's summaries forward — without running that JACOBI. Pre-seed
    // the fixed leaves so the key set matches the old solver's `final_map` exactly.
    let mut v2_map: HashMap<String, RoutineSummary> = HashMap::new();
    for (id, summary) in leaf_summaries {
        v2_map.insert(id.clone(), summary.clone());
    }

    // The loop-invariant per-SCC context (roles fixpoint reads it).
    let ctx = SccComputeCtx {
        routines_by_id: &routines_by_id,
        base_summaries: &base_summaries,
        upgraded_bindings,
        graph,
        body_avail_by_id: &body_avail_by_id,
        stable_map: &stable_map,
        leaf_summaries,
        fixed_roles,
        uncertainty_edges_by_from: &uncertainty_edges_by_from,
        dispatch_by_id: &dispatch_by_id,
        owned_sites: &owned_sites,
    };

    // One workspace-wide interned effect universe, threaded across every SCC
    // (GROWING form — `intern()` mints new PD/terminal-emission variants as
    // SCCs settle; frozen ONCE after the loop, spec lifecycle steps 1-3).
    let mut universe = GrowingEffectUniverse::new();

    // Task A2/A3: the compact db-effect row accumulator + the shared terminal-
    // set arena that DOUBLES as the db-effect feed-forward source, threaded
    // `&mut` through the per-SCC solve exactly like `universe` — frozen into a
    // `SummaryBundle` once the loop below completes.
    let mut bundle_builder = SummaryBundleBuilder::new();

    // Task A3 (spec Step 3 ⟨rev3⟩ + lifecycle step 2b): seed the RETAINED
    // fixed leaves' singleton effect classes BEFORE the solve loop — they are
    // read as settled callees' db-effect feed-forward AND project like any
    // routine (preserving their own via). This interns every leaf effect
    // identity into `universe` up front (complete pre-freeze identity
    // discovery).
    let _t = summaries_census::start();
    seed_fixed_leaf_rows(
        leaf_summaries,
        &mut universe,
        &routine_interner,
        &mut bundle_builder,
    );
    summaries_census::add_since(&summaries_census::SEED_LEAVES_NANOS, _t);

    // Summarize-stage diagnostics raised by the roles fixpoint's convergence
    // backstop. Empty on every real SCC (roles converge) — see [`RolesSccOut`].
    let mut diagnostics: Vec<SummarizeDiagnostic> = Vec::new();

    // `record_variable_id` origins for every `operation_id` that can ever
    // appear on ANY assembled summary live in `base_summaries` (all non-leaf
    // routine bases) ∪ `leaf_summaries` (every leaf's own final summary) —
    // see `build_rvid_by_opid`'s doc for the completeness argument. Built
    // ONCE, here, BEFORE the per-Tarjan-SCC loop below — NOT per SCC. This
    // used to be rebuilt inside `solve_scc_db_effects` on every call (once
    // per Tarjan SCC), an O(total-workspace-db_effects) cost paid N times —
    // O(N^2) in routine count. Hoisting it here makes it O(total) ONCE.
    let _t = summaries_census::start();
    let rvid_by_opid = build_rvid_by_opid(&base_summaries, leaf_summaries);
    summaries_census::add_since(&summaries_census::RVID_NANOS, _t);
    summaries_census::add(&summaries_census::RVID_ENTRIES, rvid_by_opid.len() as u64);

    // Phase-split attribution (observability only): accumulate wall time spent in
    // the roles-only fixpoint vs the closed-form db-effect solver across all SCCs,
    // emitted once after the loop. Instant::now() is ~20ns; the per-SCC overhead is
    // negligible and the aggregate is only serialized when a tracer is active.
    //
    // Accumulated in NANOseconds, not micros: with tens of thousands of SCCs a
    // per-SCC `as_micros()` truncation loses up to one whole microsecond EACH,
    // i.e. tens of milliseconds of systematic under-count across the loop.
    let mut roles_ns: u128 = 0;
    let mut db_ns: u128 = 0;

    // #222 §4.3 R0-R1: the solve half of R0, the row digests and Δ, from the
    // maps above; only a controlled (host) solve builds them.
    let mut seeding =
        control.map(|c| Seeding::new(c, inputs, &shared_events, &uncertainty_edges_by_from));

    for scc_entry in &scc.sccs {
        // #222 §4.4: the one seed-or-solve branch.
        if let Some(st) = seeding.as_mut() {
            if (st.control.cancel)() {
                return Err(Cancelled);
            }
            if let Some(reuse) = st.seed_from(scc_entry, graph) {
                for id in scc_entry.members.iter().filter(|id| is_recomputed(id)) {
                    let core = reuse
                        .core
                        .get(id)
                        .unwrap_or_else(|| panic!("seeded {id}: no baseline core summary"));
                    v2_map.insert(id.clone(), core.clone());
                    let old_ix = reuse
                        .bundle
                        .routine_ix(id)
                        .filter(|&ix| reuse.bundle.has_row(ix))
                        .unwrap_or_else(|| panic!("seeded {id}: no baseline bundle row"));
                    let ix = routine_interner
                        .get(id)
                        .expect("every recomputed member is interned at workspace setup");
                    let effects = reuse.bundle.db_effects(old_ix).map(|e| {
                        let identity = EffectIdentity {
                            op: e.op.to_string(),
                            table_id: e.table_id.to_string(),
                            operation_id: e.operation_id.to_string(),
                            temp: e.temp_state.clone(),
                        };
                        (identity, e.via)
                    });
                    seed_row(ix, effects, &mut universe, &mut bundle_builder);
                }
                let diag = reuse.solve.diag_of[&scc_entry.members].clone();
                diagnostics.extend(diag.clone());
                st.record(scc_entry, diag, None);
                continue;
            }
        }

        // parameter_roles from the roles-ONLY fixpoint (the old db_effects JACOBI
        // is NOT run). Reads `v2_map` as its predecessor view (this SCC not yet
        // inserted).
        let _roles_t = std::time::Instant::now();
        let RolesSccOut {
            roles,
            cap_hit_stable_members,
        } = run_one_scc_roles(scc_entry, &v2_map, &ctx);
        roles_ns += _roles_t.elapsed().as_nanos();

        // Surface the roles fixpoint's cap-hit as a summarize-stage diagnostic,
        // byte-identical to the OLD solver's message shape (severity/stage/text).
        // Never fires on the corpus (roles converge); preserves the honesty signal.
        let diag = cap_hit_stable_members
            .as_ref()
            .map(|members| SummarizeDiagnostic::non_convergence(members));
        diagnostics.extend(diag.clone());

        // New db-effect solve. Reads the SAME predecessor view (`v2_map`) for
        // side-facts; the db-effect feed-forward is on `bundle_builder` (Task
        // A3 — compact ids, no materialized `Vec<DbEffect>`). Records every
        // member's compact ROW in `bundle_builder` and returns only the
        // per-member `(uncertainties, has_unresolved_calls)` — db_effects are
        // projected lazily from the frozen bundle after the loop.
        // `body_avail_by_id` is the workspace-wide, run-invariant map built
        // once above — NOT rebuilt per SCC.
        let _db_t = std::time::Instant::now();
        let mut side_facts = solve_scc_db_effects(
            scc_entry,
            graph,
            &routines_by_id,
            &arm_rows,
            &v2_map,
            &base_summaries,
            upgraded_bindings,
            &uncertainty_edges_by_from,
            &body_avail_by_id,
            &mut universe,
            &is_recomputed,
            &routine_interner,
            &mut bundle_builder,
        );
        db_ns += _db_t.elapsed().as_nanos();

        // Assemble each member: uncertainties/has_unresolved from the solver
        // (db_effects left EMPTY here — filled from the frozen bundle's lazy
        // projection in `compute_summaries_v2_with_leaves_core`), roles from
        // the roles-only fixpoint, in_recursive_cycle from the Tarjan SCC's own
        // `recursive` flag. `roles_out` defines the exact member set (== the
        // solver's recomputed set); a missing side-facts entry falls back to
        // empty (which fails the differential loudly rather than silently
        // masking a dropped member).
        let _asm_t = summaries_census::start();
        summaries_census::add(&summaries_census::MEMBERS_ASSEMBLED, roles.len() as u64);
        for (id, parameter_roles) in roles {
            // MOVE, not clone: `side_facts` is this iteration's own map and is
            // dropped at the end of it, and `roles` is a map so `id` is distinct
            // per member — so each entry is taken at most once. Cloning here deep-
            // copied all 3,700,433 `Uncertainty` records the census counts per
            // 8020 run, a second time, purely to drop the originals.
            let (mut uncertainties, has_unresolved_calls) =
                side_facts.remove(&id).unwrap_or_default();
            // On a roles cap-hit, attach the per-member `fixpoint-capped`
            // Uncertainty EXACTLY as the OLD solver did (appended AFTER the
            // solver's dedup+sorted uncertainties, mirroring old's post-fixpoint
            // push) so v2 stays byte-identical to old on a cap. Never fires on the
            // corpus (roles converge), so the golden path is untouched.
            if cap_hit_stable_members.is_some() {
                let stable_id = stable_map.get(&id).cloned().unwrap_or_else(|| id.clone());
                uncertainties.push(Uncertainty {
                    kind: "fixpoint-capped".to_string(),
                    callsite_id: None,
                    operation_id: None,
                    routine_id: Some(stable_id),
                    interface_name: None,
                });
            }
            let assembled = RoutineSummary {
                routine_id: id.clone(),
                db_effects: Vec::new(),
                in_recursive_cycle: scc_entry.recursive,
                has_unresolved_calls,
                uncertainties,
                parameter_roles,
            };
            v2_map.insert(id, assembled);
        }
        summaries_census::add_since(&summaries_census::ASSEMBLE_NANOS, _asm_t);
        if let Some(st) = seeding.as_mut() {
            let solved = SolvedScc {
                v2_map: &v2_map,
                builder: &bundle_builder,
                universe: &universe,
                interner: &routine_interner,
            };
            st.record(scc_entry, diag, Some(solved));
        }
    }
    summaries_census::add(&summaries_census::ROLES_NANOS, roles_ns as u64);
    summaries_census::add(&summaries_census::DB_NANOS, db_ns as u64);

    // Phase-split attribution: roles-only fixpoint vs closed-form db-effect solver.
    // Emitted once (tracer-gated; no-op off-trace) so `context.compute_summaries`'s
    // cost can be attributed without per-SCC span spam.
    pt::instant_lazy("l4", "compute_summaries_v2_phase_split", || {
        json!({
            "roles_ms": (roles_ns / 1_000_000) as u64,
            "db_solver_ms": (db_ns / 1_000_000) as u64,
            "sccs": scc.sccs.len(),
        })
    });

    // Freeze the universe (spec lifecycle steps 3-7): computes `key_rank`,
    // then `finish` hash-conses the shared terminal-set arena into the
    // `EffectStore` and reorders each row's via/PD arrays to `key_rank` output
    // order. After this no new identity can be minted (compile-enforced).
    let _t = summaries_census::start();
    let bundle = bundle_builder.finish(universe.freeze(), routine_interner, rvid_by_opid);
    summaries_census::add_since(&summaries_census::FINISH_NANOS, _t);
    Ok((bundle, v2_map, diagnostics, seeding.map(|st| st.outcome)))
}

/// #222 §4.4: the caller's stop flag, and the baseline to seed from. `pub`
/// with [`L4Reuse`]: `View::prepare_l4_seeded` takes it.
pub struct L4Control<'a> {
    pub cancel: &'a dyn Fn() -> bool,
    pub reuse: Option<L4Reuse<'a>>,
}

/// The last revision's solve: its [`SolveBaseline`], bundle and core map.
pub struct L4Reuse<'a> {
    pub solve: &'a SolveBaseline,
    pub bundle: &'a SummaryBundle,
    pub core: &'a HashMap<String, RoutineSummary>,
}

/// A controlled solve stopped because `cancel` returned true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

/// What the next seeded solve compares against (§4.3): the solve half of R0,
/// one row digest per id, one diagnostic slot per SCC key.
#[derive(Debug, Clone, Default)]
pub struct SolveBaseline {
    pub solve_global: [u8; 32],
    pub rows: HashMap<String, [u8; 32]>,
    pub diag_of: HashMap<Vec<String>, Option<SummarizeDiagnostic>>,
}

/// A controlled solve's report.
#[derive(Debug, Clone)]
pub struct SolveOutcome {
    pub baseline: SolveBaseline,
    /// Keys of the re-solved SCCs, in solve order.
    pub resolved: Vec<Vec<String>>,
    pub seeded: usize,
    pub total: usize,
    /// No reuse was asked for, or the solve half of R0 differed.
    pub full: bool,
}

/// A re-solved SCC's results, read to decide whether it came out different.
struct SolvedScc<'s> {
    v2_map: &'s HashMap<String, RoutineSummary>,
    builder: &'s SummaryBundleBuilder,
    universe: &'s GrowingEffectUniverse,
    interner: &'s RoutineInterner,
}

/// The seeded solve's per-run state: Δ, the SCCs that came out different, and
/// the outcome being built.
struct Seeding<'c, 'a> {
    control: &'c L4Control<'a>,
    /// `control.reuse` when the solve half of R0 matched, else `None` (Full).
    reuse: Option<&'c L4Reuse<'a>>,
    delta: HashSet<String>,
    /// Members of re-solved SCCs that came out different (R3).
    different: HashSet<String>,
    outcome: SolveOutcome,
}

impl<'c, 'a> Seeding<'c, 'a> {
    fn new(
        control: &'c L4Control<'a>,
        inputs: &V2Inputs<'_>,
        shared_events: &HashSet<String>,
        uncertainty_edges_by_from: &HashMap<String, Vec<usize>>,
    ) -> Self {
        let solve_global = solve_global_digest(inputs.fields, inputs.graph);
        let rows = {
            let _s = pt::span("context", "l4.row_digests");
            row_digests(inputs, shared_events, uncertainty_edges_by_from)
        };
        let reuse = control
            .reuse
            .as_ref()
            .filter(|r| r.solve.solve_global == solve_global);
        let mut delta = HashSet::new();
        if let Some(r) = reuse {
            for (id, digest) in &rows {
                if r.solve.rows.get(id) != Some(digest) {
                    delta.insert(id.clone());
                }
            }
            for id in r.solve.rows.keys() {
                if !rows.contains_key(id) {
                    delta.insert(id.clone());
                }
            }
        }
        Seeding {
            control,
            reuse,
            delta,
            different: HashSet::new(),
            outcome: SolveOutcome {
                baseline: SolveBaseline {
                    solve_global,
                    rows,
                    diag_of: HashMap::new(),
                },
                resolved: Vec::new(),
                seeded: 0,
                total: inputs.scc.sccs.len(),
                full: reuse.is_none(),
            },
        }
    }

    /// R2 and R3: the baseline to seed `scc` from, or `None` to re-solve it.
    fn seed_from(&self, scc: &super::scc::Scc, graph: &PrimaryGraph) -> Option<&'c L4Reuse<'a>> {
        let reuse = self.reuse?;
        let successors = || {
            scc.members
                .iter()
                .flat_map(|m| graph.edges_by_from.get(m).into_iter().flatten())
                .map(|e| e.to.as_str())
        };
        let clean = reuse.solve.diag_of.contains_key(&scc.members)
            && !scc.members.iter().any(|m| self.delta.contains(m))
            && !successors().any(|t| self.delta.contains(t) || self.different.contains(t));
        clean.then_some(reuse)
    }

    /// Record `scc`'s diagnostic slot; a re-solved SCC (`solved`) also goes
    /// on the resolved list and, when it came out different, into R3's set.
    fn record(
        &mut self,
        scc: &super::scc::Scc,
        diag: Option<SummarizeDiagnostic>,
        solved: Option<SolvedScc<'_>>,
    ) {
        let key = scc.members.clone();
        match solved {
            None => self.outcome.seeded += 1,
            Some(s) => {
                if let Some(reuse) = self.reuse
                    && scc
                        .members
                        .iter()
                        .any(|id| came_out_different(reuse, &s, id))
                {
                    self.different.extend(scc.members.iter().cloned());
                }
                self.outcome.resolved.push(key.clone());
            }
        }
        self.outcome.baseline.diag_of.insert(key, diag);
    }
}

/// R3's "came out different" for one member: new, or its core summary or its
/// `(identity, via)` db-effect set differs from the baseline's. No
/// `record_variable_id`: the builder's identity has none (O18).
fn came_out_different(reuse: &L4Reuse<'_>, s: &SolvedScc<'_>, id: &str) -> bool {
    use std::collections::BTreeSet;
    let new: Option<BTreeSet<(String, &str)>> = s
        .interner
        .get(id)
        .and_then(|ix| s.builder.row_effects(ix))
        .map(|row| {
            row.into_iter()
                .map(|(e, via)| (s.universe.effect_key_cached(e).to_string(), via.as_str()))
                .collect()
        });
    let old: Option<BTreeSet<(String, &str)>> = reuse
        .bundle
        .routine_ix(id)
        .filter(|&ix| reuse.bundle.has_row(ix))
        .map(|ix| {
            reuse
                .bundle
                .db_effects(ix)
                .map(|e| (e.effect_key.to_string(), e.via.as_str()))
                .collect()
        });
    reuse.core.get(id) != s.v2_map.get(id) || new != old
}

/// R0's solve half: `FieldIndex` and `collided_site_callee`, sorted.
fn solve_global_digest(fields: &FieldIndex, graph: &PrimaryGraph) -> [u8; 32] {
    use std::collections::BTreeMap;
    let fields: BTreeMap<_, _> = fields.iter().collect();
    let collided: BTreeMap<_, _> = graph.collided_site_callee.iter().collect();
    sha256_of_debug(&(fields, collided))
}

/// R1's row digests (Words): per id, in sorted id order, the `Debug` text of
/// every model row of the id (model order), its call sites' upgraded
/// bindings, its out-edges, one shared-event bit per `event-dispatch` edge,
/// its uncertainty edges, its leaf summary and its fixed-role flag. A leaf
/// with no model row is digested too: its callers read its summary.
fn row_digests(
    inputs: &V2Inputs<'_>,
    shared_events: &HashSet<String>,
    uncertainty_edges_by_from: &HashMap<String, Vec<usize>>,
) -> HashMap<String, [u8; 32]> {
    use std::collections::BTreeMap;
    let mut rows_of: BTreeMap<&str, Vec<&ModelRoutine>> = BTreeMap::new();
    for r in inputs.routines {
        rows_of.entry(r.id.as_str()).or_default().push(r);
    }
    for id in inputs.leaf_summaries.keys() {
        rows_of.entry(id.as_str()).or_default();
    }
    // Each id's digest reads only its own rows and the shared maps: hashed in
    // parallel (stage 5: on CDO the serial `Debug` text of 33,285 ids was
    // ~2 s of every resident L4 fill, seeded or not).
    use rayon::prelude::*;
    let rows_of: Vec<(&str, Vec<&ModelRoutine>)> = rows_of.into_iter().collect();
    rows_of
        .into_par_iter()
        .map(|(id, rows)| {
            let bindings: Vec<_> = rows
                .iter()
                .flat_map(|r| &r.call_sites)
                .map(|cs| inputs.upgraded_bindings.get(&cs.id))
                .collect();
            let edges = inputs.graph.edges_by_from.get(id);
            let shared: Vec<bool> = edges
                .into_iter()
                .flatten()
                .filter(|e| e.kind == "event-dispatch")
                .map(|e| {
                    e.event_id
                        .as_ref()
                        .is_some_and(|ev| shared_events.contains(ev))
                })
                .collect();
            let uncertainty: Vec<_> = uncertainty_edges_by_from
                .get(id)
                .into_iter()
                .flatten()
                .map(|&i| &inputs.graph.uncertainty_edges[i])
                .collect();
            let row = (
                rows,
                bindings,
                edges,
                shared,
                uncertainty,
                inputs.leaf_summaries.get(id),
                inputs.fixed_roles.contains(id),
            );
            (id.to_string(), sha256_of_debug(&row))
        })
        .collect()
}

/// sha256 of `value`'s `Debug` text, streamed into the hasher (no `String`
/// of the whole text; final r1 FX-9).
///
/// Stated limit (final r1 FX-14): the invalidation rule is only as good as
/// this text. It must stay deterministic (T1m: two no-edit refreshes re-solve
/// nothing) and complete. A field the solve reads but `Debug` skips (a
/// custom `Debug`), or a `HashMap` whose order differs between two equal
/// values, would break it; a digest over a `HashMap` sorts it first.
pub(crate) fn sha256_of_debug(value: &impl std::fmt::Debug) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    struct Hasher(Sha256);
    impl Write for Hasher {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.update(s.as_bytes());
            Ok(())
        }
    }
    let mut h = Hasher(Sha256::new());
    write!(h, "{value:?}").expect("hashing never fails");
    h.0.finalize().into()
}

/// Compat shim (spec Part A, "Public API"): wraps
/// [`compute_summaries_v2_bundle_with_leaves`] and rebuilds the legacy
/// `HashMap<String, RoutineSummary>` shape FROM the bundle's lazy `db_effects`
/// view, for every routine that has a compact row — proving the lazy view
/// reproduces the SAME `db_effects` the per-SCC solve recorded. A row exists for
/// both RECOMPUTED routines AND every RETAINED fixed leaf: `seed_fixed_leaf_rows`
/// normalizes each fixed leaf into a singleton-class compact row (spec ⟨rev3⟩)
/// before the solve loop, so its `db_effects` here are re-projected through the
/// SAME `db_effects` path (one projection impl, `SummaryBundle::project_row`),
/// preserving the leaf's own per-effect `via`. Only a routine with NO compact
/// row (e.g. a routine present in an SCC but absent from the workspace routine
/// set — never interned, so no row) keeps its already-assembled `db_effects`
/// untouched (see `SummaryBundle::has_row`'s doc).
pub fn compute_summaries_v2_with_leaves_core(
    routines: &[ModelRoutine],
    graph: &PrimaryGraph,
    scc: &SccResult,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    fields: &FieldIndex,
    leaf_summaries: &HashMap<String, RoutineSummary>,
    fixed_roles: &HashSet<String>,
) -> (HashMap<String, RoutineSummary>, Vec<SummarizeDiagnostic>) {
    let (bundle, mut map, diagnostics) = compute_summaries_v2_bundle_with_leaves(
        routines,
        graph,
        scc,
        upgraded_bindings,
        fields,
        leaf_summaries,
        fixed_roles,
    );
    for (id, summary) in map.iter_mut() {
        if let Some(rix) = bundle.routine_ix(id)
            && bundle.has_row(rix)
        {
            summary.db_effects = bundle.db_effects(rix).map(|e| e.to_owned()).collect();
        }
    }
    (map, diagnostics)
}

// ---------------------------------------------------------------------------
// compute_summaries_v2 no-leaves convenience wrapper.
// ---------------------------------------------------------------------------

/// Tuple-returning v2 entry point (no fixed leaves) — a thin convenience over
/// [`compute_summaries_v2_with_leaves_core`] with an empty leaf map, returning
/// `(map, Vec<SummarizeDiagnostic>)`. `summarize_diagnostics` is the roles
/// fixpoint's cap-hit backstop, empty on every real SCC (roles converge; the
/// db_effects path is closed-form and never caps). Callers that already have a
/// fixed-leaf map call [`compute_summaries_v2_with_leaves_core`] directly.
pub fn compute_summaries_v2(
    routines: &[ModelRoutine],
    graph: &PrimaryGraph,
    scc: &SccResult,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    fields: &FieldIndex,
) -> (HashMap<String, RoutineSummary>, Vec<SummarizeDiagnostic>) {
    let no_leaves: HashMap<String, RoutineSummary> = HashMap::new();
    compute_summaries_v2_with_leaves_core(
        routines,
        graph,
        scc,
        upgraded_bindings,
        fields,
        &no_leaves,
        &HashSet::new(),
    )
}

/// LEAN no-leaves entry point (⟨Task B1⟩ — the analyze-path RSS win). Returns the
/// workspace-complete [`SummaryBundle`] alongside the settled map WITHOUT the
/// per-member `Vec<DbEffect>` re-materialization the compat shim
/// [`compute_summaries_v2_with_leaves_core`] performs. The returned map's
/// `db_effects` stay EMPTY (as assembled by
/// [`compute_summaries_v2_bundle_with_leaves`], see its member-assembly loop) while
/// `uncertainties` / `parameter_roles` / `has_unresolved_calls` / `in_recursive_cycle`
/// are fully populated — exactly the fields the analyze path
/// ([`crate::engine::l5::detector_context::build_detector_context`]) consumes. The
/// db-effect rows remain QUERYABLE through the returned bundle (lazy `db_effects(rix)`
/// projection / an on-demand `ReverseEffectIndex`), so no per-routine owned
/// `Vec<DbEffect>` is ever expanded on this path. Callers that DO read
/// `RoutineSummary.db_effects` (the R3a-5 projection, the differential harness) keep
/// using the materializing [`compute_summaries_v2`] / `_with_leaves_core` shims.
pub fn compute_summaries_v2_bundle(
    routines: &[ModelRoutine],
    graph: &PrimaryGraph,
    scc: &SccResult,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    fields: &FieldIndex,
) -> (
    SummaryBundle,
    HashMap<String, RoutineSummary>,
    Vec<SummarizeDiagnostic>,
) {
    let no_leaves: HashMap<String, RoutineSummary> = HashMap::new();
    compute_summaries_v2_bundle_with_leaves(
        routines,
        graph,
        scc,
        upgraded_bindings,
        fields,
        &no_leaves,
        &HashSet::new(),
    )
}

/// The SHARED per-SCC compute context — the workspace-wide lookup structures the
/// v2 roles fixpoint reads (all keyed by internal RoutineId, so a single SCC's
/// loop reads only the entries it needs). Built by
/// [`compute_summaries_v2_bundle_with_leaves`] and passed to
/// [`run_one_scc_roles`].
pub struct SccComputeCtx<'a> {
    pub routines_by_id: &'a HashMap<String, &'a ModelRoutine>,
    pub base_summaries: &'a HashMap<String, RoutineSummary>,
    pub upgraded_bindings: &'a HashMap<String, Vec<UpgradedBinding>>,
    pub graph: &'a PrimaryGraph,
    pub body_avail_by_id: &'a HashMap<String, bool>,
    pub stable_map: &'a HashMap<String, String>,
    pub leaf_summaries: &'a HashMap<String, RoutineSummary>,
    /// Members that keep their base roles plus their dispatch's presence facts
    /// (see [`compute_summaries_v2_bundle_with_leaves`]).
    pub fixed_roles: &'a HashSet<String>,
    /// `graph.uncertainty_edges` indexed by source routine id (indices into
    /// `graph.uncertainty_edges`, pushed in GLOBAL order) — an O(1) per-routine
    /// lookup of "this routine's uncertainty edges" instead of scanning the whole
    /// workspace list per routine. Same edges, same order, byte-identical.
    pub uncertainty_edges_by_from: &'a HashMap<String, Vec<usize>>,
    /// Each event publisher's dispatch bindings (#107), only for routines with
    /// a non-empty result.
    pub(crate) dispatch_by_id: &'a HashMap<String, Vec<ParamDispatch>>,
    /// A collided id's owned call sites (#160 step 11b §4.6), read by
    /// [`compose_roles_only`] instead of one row's sites.
    pub(crate) owned_sites: &'a HashMap<&'a str, Vec<&'a PCallSite>>,
}

/// A diagnostic surfaced by the L4 summarize stage — presently just the JACOBI
/// fixed-point cap-hit (below). Structurally identical to
/// `root_classification::InfraDiagnostic` / `l5::registry::Diagnostic`
/// (severity/stage/message), the shape every engine layer uses for its own
/// diagnostics; kept local to `l4` rather than importing `l5::registry::Diagnostic`
/// so this module does not gain an upward dependency. `gate/run.rs` converts it
/// into the shared `Diagnostic` at the TS-order "summarizeDiagnostics" slot
/// exactly like it already does for `InfraDiagnostic` at the "overlay" slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummarizeDiagnostic {
    pub severity: String,
    pub stage: String,
    pub message: String,
}

/// The tail a non-convergence diagnostic's message carries after the line
/// `l4::analysis::build_l4` prints. `l4::analysis::render_warnings` strips it to render that
/// line, and renders nothing for a message without it (#160 §4.4.7).
pub(crate) const NON_CONVERGENCE_TAIL: &str = "; its facts are lower-confidence";

impl SummarizeDiagnostic {
    /// The roles fixpoint's cap-hit diagnostic for the SCC `members`,
    /// byte-identical to the OLD solver's message shape (severity/stage/text).
    pub(crate) fn non_convergence(members: &[impl AsRef<str>]) -> Self {
        let members: Vec<&str> = members.iter().map(AsRef::as_ref).collect();
        SummarizeDiagnostic {
            severity: "warning".to_string(),
            stage: "summarize".to_string(),
            message: format!(
                "Summary fixed-point did not converge for SCC [{}]{NON_CONVERGENCE_TAIL}",
                members.join(", ")
            ),
        }
    }
}

/// One member's roles for a pass: [`compose_roles_only`], or, for a
/// `fixed_roles` member, its base roles (#70) with only its dispatch's presence
/// facts folded in (#107 Design 6; no walker, so its path facts stay unknown).
fn member_roles(
    ctx: &SccComputeCtx,
    routine: &ModelRoutine,
    base_roles: &[RecordRoleSummary],
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
) -> Vec<RecordRoleSummary> {
    let dispatch = ctx
        .dispatch_by_id
        .get(&routine.id)
        .map_or(&[][..], Vec::as_slice);
    if ctx.fixed_roles.contains(&routine.id) {
        let mut roles: Vec<RecordRoleSummary> = base_roles.iter().map(clone_role).collect();
        fold_dispatch_presence(
            &mut roles,
            dispatch,
            snapshot,
            final_map,
            ctx.body_avail_by_id,
        );
        return roles;
    }
    compose_roles_only(
        routine,
        &projection::sites_of(ctx.owned_sites, routine),
        base_roles,
        snapshot,
        final_map,
        ctx.upgraded_bindings,
        ctx.graph,
        ctx.body_avail_by_id,
        dispatch,
    )
}

/// A capped `fixed_roles` member's roles (F1-CR3): its base roles, with every
/// dispatch of a record parameter folded as UNSEEN, since the round-cap
/// snapshot its exact dispatch was folded from had not converged.
fn fixed_roles_on_cap(ctx: &SccComputeCtx, id: &str) -> Vec<RecordRoleSummary> {
    let mut roles: Vec<RecordRoleSummary> = ctx
        .base_summaries
        .get(id)
        .map_or(&[][..], |b| b.parameter_roles.as_slice())
        .iter()
        .map(clone_role)
        .collect();
    let unseen: Vec<ParamDispatch> = ctx
        .dispatch_by_id
        .get(id)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|d| ParamDispatch {
            kind: DispatchKind::Unseen { too_many: false },
            sequences: Vec::new(),
            ..d.clone()
        })
        .collect();
    let none = HashMap::new();
    fold_dispatch_presence(&mut roles, &unseen, &none, &none, ctx.body_avail_by_id);
    roles
}

// ---------------------------------------------------------------------------
// run_one_scc_roles — the roles-ONLY per-SCC fixpoint (v2 role harvest).
// ---------------------------------------------------------------------------

/// The roles-only convergence signal: EXACTLY the `parameter_roles` component of
/// [`summary_change_key`] for a stable-projected summary carrying these roles.
/// `db_effects` / `uncertainties` are irrelevant to that component, so a
/// roles-only summary (both empty) yields the identical roles slice. Routing
/// through the SAME `summary_change_key` the old full fixpoint used GUARANTEES the
/// roles change signal is byte-identical to what the retired `run_one_scc`
/// compared on for roles — this is not a re-invented key.
fn roles_change_key(
    routine_id: &str,
    roles: &[RecordRoleSummary],
    stable_map: &HashMap<String, String>,
) -> Vec<Vec<String>> {
    let summary = RoutineSummary {
        routine_id: routine_id.to_string(),
        db_effects: Vec::new(),
        in_recursive_cycle: false,
        has_unresolved_calls: false,
        uncertainties: Vec::new(),
        parameter_roles: roles.iter().map(clone_role).collect(),
    };
    let proj = project_summary_to_stable(routine_id, &summary, stable_map);
    summary_change_key(&proj).parameter_roles
}

/// The result of the roles-ONLY per-SCC fixpoint ([`run_one_scc_roles`]): each
/// member's settled `parameter_roles`, PLUS a cap-hit witness.
/// `cap_hit_stable_members` is `Some(sorted stable ids)` iff the roles JACOBI hit
/// `MAX_FIXED_POINT_ITERATIONS` without converging — the SAME honesty signal the
/// old whole-summary fixpoint raised (a `SummarizeDiagnostic` at the summarize
/// stage + a per-member `fixpoint-capped` `Uncertainty`). It is `None` on
/// convergence, which is EVERY real corpus/fixture SCC (roles converge — the old
/// fixpoint never cap-hit there, verified by the 10-fixture + CDO whole-program
/// differential), so the witness stays inert on the byte-identical golden path.
///
/// The db_effects path in v2 is closed-form and CANNOT cap, so this roles cap is
/// the only convergence backstop v2 can raise. When the OLD whole-summary fixpoint
/// caps for a db_effects-only reason (roles converged), v2 cannot reproduce it —
/// but that never happens on the corpus (old fully converges), and the goldens
/// gate would catch it as a divergence if it ever did.
struct RolesSccOut {
    roles: Vec<(String, Vec<RecordRoleSummary>)>,
    cap_hit_stable_members: Option<Vec<String>>,
}

impl RolesSccOut {
    /// Constructor for the convergent (no cap) case — every real SCC.
    fn converged(roles: Vec<(String, Vec<RecordRoleSummary>)>) -> Self {
        Self {
            roles,
            cap_hit_stable_members: None,
        }
    }
}

/// Compute ONE SCC's settled `parameter_roles` per member — the roles-ONLY
/// fixpoint that replaced the retired full Jacobi solver (`run_one_scc`) on the
/// v2 path. It runs [`compose_roles_only`] (roles slice only), so the old
/// db_effects JACOBI — which materialized ~9k-effect string sets every pass — is
/// never run during the v2 role harvest. Convergence is driven by the roles change signal
/// ONLY ([`roles_change_key`], == the old `summary_change_key`'s `parameter_roles`
/// slice).
///
/// ## Why this converges to the old fixpoint's EXACT roles
///
/// `parameter_roles` are db_effects-INDEPENDENT: [`compose_roles_only`] seeds from
/// `base_roles`, and both the cross-call fold and `cfg_walker::walk_param` read
/// ONLY callee `parameter_roles` — never callee `db_effects` / `uncertainties` /
/// `has_unresolved_calls` (verified: `cfg_walker.rs` has zero `db_effects`
/// references). So a member's roles are a pure function of its callees' roles. The
/// old full fixpoint's roles trajectory (round-by-round) is therefore IDENTICAL to
/// a roles-only Jacobi's: the extra recomputes the old fixpoint does when a
/// callee's db_effects churn (with roles unchanged) are provable no-ops for roles.
/// Dirtying a caller on the roles-slice change (rather than the whole-summary
/// change) reproduces the same per-round roles as full-Jacobi-on-roles, which
/// equals the roles subsystem of full-Jacobi-on-the-whole-summary. Cap parity: the
/// same `MAX_FIXED_POINT_ITERATIONS` bound — if roles never settle, the old
/// whole-summary fixpoint cannot settle either (roles are one of its convergence
/// components), so both stop at round `MAX` with the same round-`MAX` roles.
///
/// Mirrors the retired `run_one_scc`'s structure (JACOBI freeze/dirty-frontier
/// discipline) exactly, but carries roles-only summaries and drops the trace / cap-diagnostic
/// / cap-hit-uncertainty machinery (those belong to the db/uncertainty facts the
/// v2 solver owns, not to roles).
fn run_one_scc_roles(
    scc_entry: &super::scc::Scc,
    predecessor_final_map: &HashMap<String, RoutineSummary>,
    ctx: &SccComputeCtx,
) -> RolesSccOut {
    let leaf_summaries = ctx.leaf_summaries;

    // A roles-carrying, db_effects-EMPTY RoutineSummary — the only shape the
    // snapshot / in_progress maps need to feed callee `parameter_roles` to callers.
    fn roles_summary(id: &str, roles: Vec<RecordRoleSummary>) -> RoutineSummary {
        RoutineSummary {
            routine_id: id.to_string(),
            db_effects: Vec::new(),
            in_recursive_cycle: false,
            has_unresolved_calls: false,
            uncertainties: Vec::new(),
            parameter_roles: roles,
        }
    }

    if !scc_entry.recursive {
        // Non-recursive SCC: single pass (mirrors the retired run_one_scc's
        // early return set).
        let id = match scc_entry.members.first() {
            Some(id) => id,
            None => return RolesSccOut::converged(Vec::new()),
        };
        if leaf_summaries.contains_key(id) {
            return RolesSccOut::converged(Vec::new());
        }
        let routine = match ctx.routines_by_id.get(id) {
            Some(r) => r,
            None => return RolesSccOut::converged(Vec::new()),
        };
        let base_roles = ctx
            .base_summaries
            .get(id)
            .map(|b| b.parameter_roles.as_slice())
            .unwrap_or(&[]);
        let empty_snapshot: HashMap<String, RoutineSummary> = HashMap::new();
        let roles = member_roles(
            ctx,
            routine,
            base_roles,
            &empty_snapshot,
            predecessor_final_map,
        );
        return RolesSccOut::converged(vec![(id.clone(), roles)]);
    }

    // Recursive SCC — JACOBI fixed-point on roles only.
    //
    // Seed in_progress with base roles (leaves excluded: read from predecessor).
    let mut in_progress: HashMap<String, RoutineSummary> = HashMap::new();
    for id in &scc_entry.members {
        if leaf_summaries.contains_key(id) {
            continue;
        }
        if let Some(base) = ctx.base_summaries.get(id) {
            in_progress.insert(
                id.clone(),
                roles_summary(id, base.parameter_roles.iter().map(clone_role).collect()),
            );
        }
    }

    // Per-member cached roles change key of the CURRENT in_progress value. Seeded
    // from the base roles so the first round compares composed-vs-base exactly as
    // run_one_scc's `fp(snapshot == base)` did — but on the roles slice only.
    let mut key_cache: HashMap<String, Vec<Vec<String>>> = HashMap::new();
    for id in &scc_entry.members {
        if leaf_summaries.contains_key(id) {
            continue;
        }
        if let Some(s) = in_progress.get(id) {
            key_cache.insert(
                id.clone(),
                roles_change_key(id, &s.parameter_roles, ctx.stable_map),
            );
        }
    }

    // Intra-SCC dependents: for each member m, the members that CALL it. Roles read
    // callees EXCLUSIVELY through `edges_by_from[from].to` (the cross-call fold AND
    // the cfg walker both resolve callees that way), so these edges capture every
    // intra-SCC roles dependency — identical to the retired run_one_scc's
    // dependents graph.
    let member_set: std::collections::HashSet<&String> = scc_entry.members.iter().collect();
    let mut dependents: HashMap<&String, Vec<&String>> = HashMap::new();
    for m in &scc_entry.members {
        if let Some(edges) = ctx.graph.edges_by_from.get(m) {
            for e in edges {
                if member_set.contains(&e.to) {
                    dependents.entry(&e.to).or_default().push(m);
                }
            }
        }
    }

    // Dirty frontier. First round: every non-leaf member dirty.
    let mut dirty: std::collections::BTreeSet<String> = scc_entry
        .members
        .iter()
        .filter(|m| !leaf_summaries.contains_key(*m))
        .cloned()
        .collect();

    let mut iterations = 0usize;
    let mut changed = true;
    // Cap-hit witness — sorted stable member ids when the roles fixpoint fails to
    // converge within MAX_FIXED_POINT_ITERATIONS. `None` (converged) on every real
    // SCC; see [`RolesSccOut`].
    let mut cap_hit_stable_members: Option<Vec<String>> = None;

    while changed {
        changed = false;
        iterations += 1;

        // JACOBI: freeze prior-pass state via mem::take; recomputed members
        // accumulate in next_pass; unchanged members carried back by move.
        let snapshot: HashMap<String, RoutineSummary> = std::mem::take(&mut in_progress);
        let mut next_pass: HashMap<String, RoutineSummary> = HashMap::new();
        let mut next_dirty: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        for id in &scc_entry.members {
            if leaf_summaries.contains_key(id) {
                continue;
            }
            if !dirty.contains(id) {
                // No callee's ROLES changed last round ⇒ compose_roles_only(m,
                // snapshot) is a deterministic function of the same role inputs ⇒
                // bit-identical roles. Skip; the value is carried in the merge below.
                continue;
            }
            let routine = match ctx.routines_by_id.get(id) {
                Some(r) => r,
                None => continue,
            };
            let base_roles = ctx
                .base_summaries
                .get(id)
                .map(|b| b.parameter_roles.as_slice())
                .unwrap_or(&[]);
            let next_roles = member_roles(
                ctx,
                routine,
                base_roles,
                &snapshot,             // FROZEN: all reads from the prior pass
                predecessor_final_map, // settled summaries for already-processed SCCs
            );
            let next_key = roles_change_key(id, &next_roles, ctx.stable_map);
            let member_changed = key_cache.get(id) != Some(&next_key);
            if member_changed {
                changed = true;
                key_cache.insert(id.clone(), next_key);
                if let Some(deps) = dependents.get(id) {
                    for dep in deps {
                        next_dirty.insert((*dep).clone());
                    }
                }
            }
            next_pass.insert(id.clone(), roles_summary(id, next_roles));
        }

        // Carry over members not recomputed this round; recomputed members
        // overwrite. Bit-identical to a full-Jacobi `in_progress = next_pass`.
        let mut merged = snapshot;
        for (k, v) in next_pass {
            merged.insert(k, v);
        }
        in_progress = merged;
        dirty = next_dirty;

        // A TRUE cap only: a round that converged on the cap round is not capped.
        if changed && iterations >= roles_iteration_cap() {
            // Same cap the retired run_one_scc used. Roles-only convergence
            // cannot outlast the
            // old whole-summary fixpoint (roles are one of its components), so a
            // cap-hit here mirrors a cap-hit there with the same round-MAX roles.
            // Record the honesty signal EXACTLY as the old `run_one_scc` did
            // (summary_runner.rs FIX 4): a deterministic, modelInstanceId-
            // independent, sorted stable-id member list. The caller
            // (`compute_summaries_v2_with_leaves_core`) turns this into the
            // `SummarizeDiagnostic` + per-member `fixpoint-capped` uncertainty
            // so the v2 path is byte-identical to old on a cap. The stderr
            // warning is no longer printed here: the solve's caller prints
            // `render_warnings` of the diagnostic (#160 §4.4.7).
            let mut members: Vec<&str> = scc_entry
                .members
                .iter()
                .map(|m| {
                    ctx.stable_map
                        .get(m)
                        .map(|s| s.as_str())
                        .unwrap_or(m.as_str())
                })
                .collect();
            members.sort_unstable();
            cap_hit_stable_members = Some(members.into_iter().map(str::to_string).collect());
            break;
        }
    }

    if scc_entry
        .members
        .iter()
        .any(|m| ctx.dispatch_by_id.contains_key(m))
    {
        summaries_census::dispatch_scc_rounds(iterations);
    }

    // Design 5 guard: the roles transfer is not monotone, so a capped SCC's
    // round-cap roles may be any point of an oscillation. Publish the opaque
    // role instead, which every reader already treats as "cannot see".
    // A `fixed_roles` member keeps its body-local base roles (Design 6: no
    // walker computes them), but its dispatch presence was folded from the
    // unconverged snapshot, so it is widened as an unseen dispatch.
    let capped = cap_hit_stable_members.is_some();
    let mut out: Vec<(String, Vec<RecordRoleSummary>)> = Vec::new();
    for id in &scc_entry.members {
        if let Some(s) = in_progress.remove(id) {
            let roles = if !capped {
                s.parameter_roles
            } else if ctx.fixed_roles.contains(id) {
                fixed_roles_on_cap(ctx, id)
            } else {
                s.parameter_roles.iter().map(opaque_role).collect()
            };
            out.push((id.clone(), roles));
        }
    }
    RolesSccOut {
        roles: out,
        cap_hit_stable_members,
    }
}

// ---------------------------------------------------------------------------
// Project one internal RoutineSummary to stable form (for the roles-only
// fixpoint's `roles_change_key` convergence signal — see that fn above).
// ---------------------------------------------------------------------------

fn project_summary_to_stable(
    routine_id: &str,
    s: &RoutineSummary,
    stable_map: &HashMap<String, String>,
) -> PRoutineSummaryCore {
    project_routine_summary_core_internal(routine_id, s, stable_map)
}

// #222 Task 1: the seeded solve's T0a, T2 and T2b. `pub(crate)`: the
// `View` seam's parity test reads its projection (Task 2).
#[cfg(test)]
#[path = "summary_runner_seeded_tests.rs"]
pub(crate) mod summary_runner_seeded;

/// Issue #107 tests that need crate-private symbols (the binding mapping, edge
/// metadata, the roles round cap). The behaviour rows live in
/// `tests/gap/gap_issue107_publisher_roles.rs`.
#[cfg(test)]
mod issue107_tests {
    use super::*;
    use crate::engine::l4::combined_graph::build_combined_graph;
    use crate::engine::l4::scc::{SccInputGraph, tarjan_scc};
    use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
    use crate::program::model::workspace::Model;

    const APP: &str = "11111111-0000-0000-0000-000000107108";

    fn param(index: u32, name: &str, is_record: bool) -> ModelParameter {
        ModelParameter {
            index,
            name: name.to_string(),
            type_text: if is_record { "Record Cust" } else { "Integer" }.to_string(),
            is_var: true,
            is_record,
            table_name: is_record.then(|| "Cust".to_string()),
            declared_temporary: false,
            copied: Default::default(),
        }
    }

    /// Row 13 (Design 1): ONE by-name mapping, case-insensitive, quotes
    /// ignored, any subset. A hand-built subscriber whose parameter is `"Rec"`
    /// (quoted, as an ABI name could be) binds to the publisher's `Rec`; `REC`
    /// binds too; `Qty` binds by name, not position; an unknown name binds to
    /// nothing. (`pd_solve::carry_reqs` uses the same mapping: its quoted-name
    /// row is `carry_reqs_event_dispatch_ignores_quotes_in_parameter_names`.)
    #[test]
    fn row13_event_publisher_param_binds_by_name_quotes_ignored() {
        // Any model routine; only `parameters` is read, and it is hand-stated.
        let m = model("codeunit 50100 X\n{\n    procedure P()\n    begin\n    end;\n}\n");
        let mut publisher = m.workspace.routines[0].clone();
        publisher.parameters = vec![param(0, "Rec", true), param(1, "Qty", false)];
        let mut subscriber = publisher.clone();
        subscriber.parameters = vec![
            param(0, "Qty", false),
            param(1, "\"Rec\"", true),
            param(2, "REC", true),
            param(3, "Other", true),
        ];
        let got: Vec<Option<u32>> = (0..4)
            .map(|q| event_publisher_param(&publisher, &subscriber, q).map(|p| p.index))
            .collect();
        assert_eq!(got, vec![Some(1), Some(0), Some(0), None]);
    }

    fn model(src: &str) -> Model {
        let table = r#"
table 50100 Cust
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; "No.") { } }
}
"#;
        assemble_and_resolve_inline_program_default(
            &[
                ("src/Tab.al".to_string(), table.to_string()),
                ("src/Code.al".to_string(), src.to_string()),
            ],
            APP,
        )
    }

    fn id_of(m: &Model, name: &str) -> String {
        let hits: Vec<&ModelRoutine> = m
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == name)
            .collect();
        assert_eq!(hits.len(), 1, "precondition: one routine {name}");
        hits[0].id.clone()
    }

    const EDGE_SRC: &str = r#"
codeunit 50100 Pub
{
    [IntegrationEvent(false, false)]
    procedure OnMixRead(var Rec: Record Cust)
    begin
    end;

    [IntegrationEvent(false, false, true)]
    procedure OnIso(var Rec: Record Cust)
    begin
    end;
}

codeunit 50101 Sub
{
#if CLEAN
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnMixRead', '', true, false)]
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnMixRead', '', false, false)]
#endif
    local procedure HandleMixRead(var Rec: Record Cust)
    begin
        Rec.Get('A');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnMixRead', '', false, false)]
    local procedure HandlePlain(var Rec: Record Cust)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnIso', '', false, false)]
    local procedure HandleIso(var Rec: Record Cust)
    begin
    end;
}
"#;

    /// Row 5c (edge half, Design 2): a subscriber that skips on a missing
    /// license in one `#if` reading and not in the other has a model
    /// `EventEdge` with `conditional == true` (and `mixed_readings`, the census
    /// flag) and a combined `event-dispatch` edge whose `dispatch` metadata is
    /// conditional; a plain subscriber's are not; an isolated event's edge
    /// carries `isolated`. (The
    /// `Subscription.conditions` empty / `conditional_any` true half is
    /// `program::resolve::index` test
    /// `issue107_mixed_readings_set_conditional_any`.)
    #[test]
    fn row5c_edge_metadata_marks_mixed_readings_conditional() {
        let m = model(EDGE_SRC);
        let mut failures = Vec::new();
        for (sub, want) in [("HandleMixRead", true), ("HandlePlain", false)] {
            let sid = id_of(&m, sub);
            let edges: Vec<(bool, bool)> = m
                .events
                .graph
                .edges
                .iter()
                .filter(|e| e.subscriber_routine_id == sid)
                .map(|e| (e.conditional, e.mixed_readings))
                .collect();
            if edges != vec![(want, want)] {
                failures.push(format!(
                    "EventEdge {sub}: want [({want}, {want})], got {edges:?}"
                ));
            }
        }
        let graph = build_combined_graph(&m.workspace, &m.calls, &m.events.graph);
        for (publisher, sub, conditional, isolated) in [
            ("OnMixRead", "HandleMixRead", true, false),
            ("OnMixRead", "HandlePlain", false, false),
            ("OnIso", "HandleIso", false, true),
        ] {
            let (pid, sid) = (id_of(&m, publisher), id_of(&m, sub));
            let got: Vec<Option<(bool, bool)>> = graph
                .edges_by_from
                .get(&pid)
                .map(|es| {
                    es.iter()
                        .filter(|e| e.kind == "event-dispatch" && e.to == sid)
                        .map(|e| e.dispatch.as_ref().map(|d| (d.conditional, d.isolated)))
                        .collect()
                })
                .unwrap_or_default();
            if got != vec![Some((conditional, isolated))] {
                failures.push(format!(
                    "CombinedEdge {publisher} -> {sub}: want [Some(({conditional}, {isolated}))], got {got:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// Design 5 guard, forced: 0 cap hits on the fixtures and CDO
    /// never exercises the replacement, so the cap is forced to ONE round
    /// (`with_roles_iteration_cap`, a test-only override of
    /// `MAX_FIXED_POINT_ITERATIONS`). The `ws-cycle` SCC `{OnCyc, HandleCyc}`
    /// then caps, and every capped member's roles are the OPAQUE role: every
    /// presence fact and every path fact `unknown`, field lists `Unknown`; the
    /// `fixpoint-capped` diagnostic stays. A `fixed_roles` member is the
    /// exception: it keeps its base roles with its dispatch's presence facts.
    fn cyc_run(
        cap: Option<usize>,
    ) -> (
        String,
        String,
        HashMap<String, RoutineSummary>,
        Vec<SummarizeDiagnostic>,
    ) {
        cyc_run_fixed(CYC_SRC, cap, false)
    }

    const CYC_SRC: &str = r#"
codeunit 50102 Cyc
{
    [IntegrationEvent(false, false)]
    procedure OnCyc(var Rec: Record Cust; Depth: Integer)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Cyc, 'OnCyc', '', false, false)]
    local procedure HandleCyc(var Rec: Record Cust; Depth: Integer)
    begin
        if Depth > 0 then
            OnCyc(Rec, Depth - 1);
        Rec.Modify();
    end;
}
"#;

    /// `OnCyc -> HandleCyc -> Helper -> OnCyc`: only `Helper` modifies, so the
    /// `Modify` reaches `OnCyc` only in round 2 (round 1 reads `HandleCyc`'s
    /// base roles, which have none). `Other` binds no subscriber parameter, so
    /// it has no dispatch.
    const CYC_HELPER_SRC: &str = r#"
codeunit 50102 Cyc
{
    [IntegrationEvent(false, false)]
    procedure OnCyc(var Rec: Record Cust; var Other: Record Cust; Depth: Integer)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Cyc, 'OnCyc', '', false, false)]
    local procedure HandleCyc(var Rec: Record Cust; Depth: Integer)
    begin
        Helper(Rec, Depth);
    end;

    local procedure Helper(var Rec: Record Cust; Depth: Integer)
    begin
        if Depth > 0 then
            OnCyc(Rec, Rec, Depth - 1);
        Rec.Modify();
    end;
}
"#;

    /// [`cyc_run`] over `src`, with `OnCyc` in `fixed_roles` when
    /// `fix_publisher`.
    fn cyc_run_fixed(
        src: &str,
        cap: Option<usize>,
        fix_publisher: bool,
    ) -> (
        String,
        String,
        HashMap<String, RoutineSummary>,
        Vec<SummarizeDiagnostic>,
    ) {
        let m = model(src);
        let graph = build_combined_graph(&m.workspace, &m.calls, &m.events.graph);
        let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
        for (from, list) in &graph.edges_by_from {
            adjacency.insert(from.clone(), list.iter().map(|e| e.to.clone()).collect());
        }
        let scc = tarjan_scc(&SccInputGraph {
            nodes: &graph.nodes,
            edges_by_from: &adjacency,
        });
        let (pid, hid) = (id_of(&m, "OnCyc"), id_of(&m, "HandleCyc"));
        assert!(
            scc.sccs
                .iter()
                .any(|s| s.recursive && s.members.contains(&pid) && s.members.contains(&hid)),
            "precondition: OnCyc and HandleCyc form one recursive SCC"
        );
        let fields = crate::engine::l4::analysis::field_index(&m.workspace);
        let fixed: HashSet<String> = if fix_publisher {
            HashSet::from([pid.clone()])
        } else {
            HashSet::new()
        };
        let run = || {
            compute_summaries_v2_with_leaves_core(
                &m.workspace.routines,
                &graph,
                &scc,
                &m.calls.upgraded_bindings,
                &fields,
                &HashMap::new(),
                &fixed,
            )
        };
        let (map, diags) = match cap {
            Some(c) => with_roles_iteration_cap(c, run),
            None => run(),
        };
        (pid, hid, map, diags)
    }

    /// ENG-1201: of the fields that the table may have, a read counts unless a procedure has the name; a
    /// write counts always.
    ///
    /// DISCRIMINATION: without `!f.or_procedure` the read of `Rate` counts; with it on the write too,
    /// the write of `Rate` goes; without the possible fields in `field_index`, all go.
    #[test]
    fn a_possible_field_is_read_unless_it_may_be_a_call_and_written_always() {
        use crate::program::model::workspace::PossibleField;
        let mut m = model(
            "codeunit 50103 Use\n{\n    procedure Go(var P: Record Cust)\n    begin\n        if P.Flag and \
             (P.Rate = 1) then;\n        P.Validate(Flag);\n        P.Validate(Rate);\n    end;\n}\n",
        );
        let table = (m.workspace.tables.iter_mut())
            .find(|t| t.name == "Cust")
            .unwrap();
        for (name, or_procedure) in [("Flag", false), ("Rate", true)] {
            let mut field = table.fields[0].clone();
            field.id = name.to_string();
            field.name = name.to_string();
            table.possible_fields.push(PossibleField {
                field,
                or_procedure,
            });
        }
        let fields = crate::engine::l4::analysis::field_index(&m.workspace);
        let go = m.workspace.routines.iter().find(|r| r.name == "Go");
        let roles = compute_record_roles(go.unwrap(), &fields);
        let known =
            |names: &[&str]| FieldList::Known(names.iter().map(|n| n.to_string()).collect());
        assert_eq!(roles[0].reads_fields, known(&["Flag"]));
        assert_eq!(roles[0].writes_fields, known(&["Flag", "Rate"]));
    }

    #[test]
    fn forced_roles_cap_publishes_the_opaque_role() {
        let (pid, hid, map, diags) = cyc_run(Some(1));
        assert!(!diags.is_empty(), "precondition: the forced cap fires");
        let mut failures = Vec::new();
        for (name, id) in [("OnCyc", &pid), ("HandleCyc", &hid)] {
            let Some(r) = map
                .get(id)
                .and_then(|s| s.parameter_roles.iter().find(|r| r.parameter_index == 0))
            else {
                failures.push(format!("{name}: no role for Rec"));
                continue;
            };
            let presences = [
                ("persistsCurrentRecord", r.persists_current_record),
                ("setBasedDbWrites", r.set_based_db_writes),
                ("validatesParam", r.validates_param),
                ("copiesIntoParam", r.copies_into_param),
                ("resetsFiltersOnParam", r.resets_filters_on_param),
                ("loadsFromDbParam", r.loads_from_db_param),
                ("initialisesParam", r.initialises_param),
                ("mutatesParam", r.mutates_param),
                ("requiresLoadedAtEntry", r.requires_loaded_at_entry),
                ("mutatesBeforeLoad", r.mutates_before_load),
                ("dirtyAtExit", r.dirty_at_exit),
            ];
            for (k, v) in presences {
                if v != EffectPresence::Unknown {
                    failures.push(format!("{name}.{k}: want Unknown, got {v:?}"));
                }
            }
            for (k, v) in [
                (
                    "requiredLoadedFieldsAtEntry",
                    &r.required_loaded_fields_at_entry,
                ),
                (
                    "currentLoadedFieldsAtExit",
                    &r.current_loaded_fields_at_exit,
                ),
            ] {
                if *v != crate::engine::l4::summary::FieldList::Unknown {
                    failures.push(format!("{name}.{k}: want Unknown, got {v:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// #160 §4.4.7: a REAL cap's diagnostic renders the line the solver printed
    /// for that SCC before step 2 (`run_one_scc_roles`' deleted `eprintln!`),
    /// so the producer's message and `render_warnings` cannot drift apart. The
    /// literal is the line that `eprintln!` printed on this run (captured
    /// 2026-10-19, before Task 27 deleted it); `build_l4` now prints it.
    #[test]
    fn forced_roles_cap_renders_the_printed_warning() {
        let (_, _, _, diags) = cyc_run(Some(1));
        assert_eq!(
            crate::engine::l4::analysis::render_warnings(&diags),
            [CYC_CAPPED_LINE]
        );
    }

    /// The line a forced cap (1 round) on [`CYC_SRC`]'s SCC prints.
    const CYC_CAPPED_LINE: &str = "warning: summarize: Summary fixed-point did not converge for SCC \
         [11111111-0000-0000-0000-000000107108:Codeunit:50102#2e36a9e68f534bbc0875318b65eccb1c08e5e1b650dfc5a41b0bda18e6d609d4, \
         11111111-0000-0000-0000-000000107108:Codeunit:50102#d6aaac084552537da4ab830ae0a027d3c33b3a4e9773a712e0ceb0922f73890c]";

    /// The marker of [`build_l4_prints_the_capped_line_once_child`]; only that
    /// `#[ignore]`d child reads it (TLS-243: an exported marker skips nothing).
    const CHILD: &str = "AL_SEM_BUILD_L4_PRINT_CHILD";

    /// The child half of [`build_l4_prints_the_capped_line_once`].
    #[test]
    #[ignore = "run by build_l4_prints_the_capped_line_once as a child"]
    fn build_l4_prints_the_capped_line_once_child() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let m = model(CYC_SRC);
        let rel = crate::engine::l4::exec_relation::ExecRelation::single_app(&m);
        let req = crate::engine::l4::analysis::L4Request {
            extra_diagnostics: vec![],
            control: None,
        };
        let (l4, _) = with_roles_iteration_cap(1, || {
            crate::engine::l4::analysis::build_l4(&m, &rel, req, None)
        });
        assert_eq!(l4.warnings, [CYC_CAPPED_LINE], "precondition: capped");
    }

    /// #160 §4.4.7: `build_l4` is the ONE print site. A child copy of this
    /// test binary ([`build_l4_prints_the_capped_line_once_child`]) runs
    /// `build_l4` on [`CYC_SRC`] under a
    /// forced cap with `--nocapture`; its stderr must hold the capped line
    /// exactly once (the solver itself no longer prints). The child is the
    /// only way to read the print: libtest's capture is not readable from a
    /// test. DISCRIMINATION (2026-10-19): `build_l4` not printing fails with
    /// `left: []`; printing each line twice fails with two lines; restored, it
    /// passes.
    #[test]
    fn build_l4_prints_the_capped_line_once() {
        const NAME: &str = "engine::l4::summary_runner::issue107_tests::build_l4_prints_the_capped_line_once_child";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                NAME,
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "the child ran the test\nstdout: {stdout}\nstderr: {stderr}"
        );
        let printed: Vec<&str> = stderr
            .lines()
            .filter(|l| l.starts_with("warning: summarize:"))
            .collect();
        assert_eq!(printed, [CYC_CAPPED_LINE], "stderr: {stderr}");
    }

    /// Negative control for the guard above: the same SCC with a cap that it
    /// converges within is NOT capped. `n` is the round it converges on; at
    /// `cap == n` the last round did not change, so it must keep its real
    /// roles and record no cap.
    #[test]
    fn converged_roles_scc_is_never_treated_as_capped() {
        // Measured: the last round changes nothing on round 3 (cap 2 still caps).
        let n = 3;
        assert!(
            !cyc_run(Some(n - 1)).3.is_empty(),
            "precondition: one round fewer really caps this SCC"
        );
        let uncapped = cyc_run(None);
        assert!(uncapped.3.is_empty(), "no override: no cap");
        for cap in [n, 1000] {
            let (pid, hid, map, diags) = cyc_run(Some(cap));
            assert!(diags.is_empty(), "cap {cap}: converged SCC records no cap");
            for id in [&pid, &hid] {
                assert_eq!(
                    map[id].parameter_roles, uncapped.2[id].parameter_roles,
                    "cap {cap}: roles equal the uncapped roles"
                );
            }
            assert_eq!(
                map[&hid].parameter_roles[0].persists_current_record,
                EffectPresence::Yes,
                "cap {cap}: real role, not opaque"
            );
        }
    }

    /// A capped SCC replaces its walker-computed members' roles with the
    /// opaque role (`HandleCyc`). A `fixed_roles` member (here `OnCyc`,
    /// hand-stated) is not opaque: a parameter with no dispatch (`Other`) keeps
    /// its base role exactly (the uncapped one, not the opaque one), while a
    /// dispatched parameter's (`Rec`) presence, folded from the unconverged
    /// snapshot, is widened as an unseen dispatch (F1-CR3):
    /// `persistsCurrentRecord` and `loadsFromDbParam` `unknown`. (Before
    /// F1-CR3 this test pinned `OnCyc`'s round-1 `yes` / `no` on `CYC_SRC`;
    /// an empty publisher's dispatched parameter widened is the opaque role,
    /// so the test moved to `CYC_HELPER_SRC`, whose `Other` shows the base
    /// facts staying.)
    #[test]
    fn forced_roles_cap_keeps_a_fixed_roles_members_roles() {
        let (pid, _, uncapped, _) = cyc_run_fixed(CYC_HELPER_SRC, None, true);
        let (pid2, hid, map, diags) = cyc_run_fixed(CYC_HELPER_SRC, Some(1), true);
        assert_eq!(pid, pid2);
        assert!(!diags.is_empty(), "precondition: the forced cap fires");
        let role = |m: &HashMap<String, RoutineSummary>, id: &String, i: u32| {
            m[id]
                .parameter_roles
                .iter()
                .find(|r| r.parameter_index == i)
                .cloned()
                .expect("a role")
        };
        let rec = role(&map, &pid, 0);
        assert_eq!(rec.persists_current_record, EffectPresence::Unknown, "Rec");
        assert_eq!(rec.loads_from_db_param, EffectPresence::Unknown, "Rec");
        let other = role(&map, &pid, 1);
        assert_eq!(other, role(&uncapped, &pid, 1), "Other keeps its base role");
        assert_ne!(other, opaque_role(&other), "Other is not the opaque role");
        assert_eq!(
            role(&map, &hid, 0).persists_current_record,
            EffectPresence::Unknown,
            "HandleCyc stays opaque"
        );
    }

    /// F1-CR3: a `fixed_roles` member's dispatch presence is composed from the
    /// unconverged snapshot, so on a cap it is widened as an unseen dispatch.
    /// `OnCyc -> HandleCyc -> Helper -> OnCyc`, only `Helper` modifies: after
    /// round 1 `OnCyc` has folded `HandleCyc`'s base roles only (`No`). Capped
    /// there, `OnCyc`'s persistence must not be that `No`.
    #[test]
    fn forced_roles_cap_widens_a_fixed_members_unconverged_dispatch() {
        let (pid, _, uncapped, diags) = cyc_run_fixed(CYC_HELPER_SRC, None, true);
        assert!(diags.is_empty(), "precondition: converges uncapped");
        assert_eq!(
            uncapped[&pid].parameter_roles[0].persists_current_record,
            EffectPresence::Yes,
            "precondition: the converged OnCyc persists"
        );
        let (pid, _, map, diags) = cyc_run_fixed(CYC_HELPER_SRC, Some(1), true);
        assert!(!diags.is_empty(), "precondition: the forced cap fires");
        assert_ne!(
            map[&pid].parameter_roles[0].persists_current_record,
            EffectPresence::No,
            "capped OnCyc must not publish an incomplete No"
        );
    }
}

/// Engine limits B5: the base summary's FlowField reads.
#[cfg(test)]
mod flow_field_tests {
    use super::*;
    use crate::program::body::features::PTempState;
    use crate::program::model::flow_fields::{FlowFieldRead, FlowFieldSource};

    fn known_false() -> PTempState {
        PTempState {
            kind: "known".into(),
            value: Some(false),
            parameter_index: None,
        }
    }

    /// Hand-stated: a persistent `CalcFields` on table T whose FlowField
    /// counts T itself, and one over table U. The read of T is one effect, the
    /// read of U another; nothing else.
    #[test]
    fn a_flowfield_over_its_own_table_is_one_effect() {
        let mut r = crate::engine::l5::test_support::routine("R", "procedure");
        let mut op = crate::engine::l5::test_support::record_op(
            "R/op0",
            "CalcFields",
            "Rec",
            Some("app/table/1"),
            Vec::new(),
            false,
        );
        op.temp_state.set(Some(known_false()));
        op.flow_field_reads = vec![
            FlowFieldRead {
                field: "Child Count".to_string(),
                source: FlowFieldSource::Table {
                    table_id: "app/table/1".to_string(),
                    temporary: false,
                },
            },
            FlowFieldRead {
                field: "Total".to_string(),
                source: FlowFieldSource::Table {
                    table_id: "app/table/2".to_string(),
                    temporary: false,
                },
            },
        ];
        r.record_operations = vec![op];
        let s = base_intraprocedural_summary(&r, &HashMap::new(), &FieldIndex::new());
        let got: Vec<(&str, &str)> = s
            .db_effects
            .iter()
            .map(|e| (e.op.as_str(), e.table_id.as_str()))
            .collect();
        assert_eq!(
            got.iter().filter(|(_, t)| *t == "app/table/1").count(),
            1,
            "{got:?}"
        );
        assert_eq!(
            got.iter().filter(|(_, t)| *t == "app/table/2").count(),
            1,
            "{got:?}"
        );
        assert_eq!(got.len(), 2, "{got:?}");
    }
}
