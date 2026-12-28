//! ENG-499: does a `Validate` write its record? `Validate` writes no row itself (ENG-185), but the field's
//! `OnValidate` runs on the caller's record in memory and may write it (`Modify()`, directly, through a
//! helper it hands `Rec` to by `var`, or through a table procedure it calls on `Rec`), and so may a
//! subscriber of the table's validate events through its `var Rec`. On a record that was never loaded that
//! write saves a row built from defaults: d11 reports the `Validate` then.
//!
//! [`RecordPersists`] answers "may routine R persist its record variable V" (`record_state::l4_role` =
//! `persistsCurrent`: `Modify`, `Insert`, `Rename`) for every (routine, variable) pair at once: the direct
//! persists, propagated backwards over a resolved binding that shares the caller's record (`shares_argument`:
//! by `var`, or a by-value RecordRef the callee does not replace, ENG-243) and a resolved table procedure
//! called on a record, bare or as `V.Proc()`. A worklist, so cycle-safe with no depth bound, as
//! `record_loaded::param_loads`. A "may" fact: branching is ignored, except that an operation no path reaches
//! (`may_load::op_never_runs`) writes nothing. Every uncertainty (no body, an incomplete parse, a callee not
//! `Resolved` (except a bare call under `with` the resolver leaves unresolved because the calling object declares
//! the name: its own procedure is followed, a maybe-write), a by-value `Record` argument) proves nothing, so no finding. Not followed (cards): a write by a subscriber
//! of an event the OnValidate raises; a call inside dependency code, which has no call edges in the detectors'
//! model, so a dependency OnValidate is seen through its own operations only.

use std::collections::HashMap;

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::may_load::op_never_runs;
use crate::engine::l5::detectors::{
    anchor_of, before_anchor, binding_source, call_site_loads, callee_loads_param,
    receiver_name_lc, shares_argument,
};
use crate::engine::l5::finding::EvidenceStep;
use crate::program::body::features::{PAnchor, PCallSite, PCallee};
use crate::program::model::calls::{CallEdge, CallTarget, UnknownReason};
use crate::program::model::taxonomy::{DispatchKind, Resolution};
use crate::program::model::workspace::{Model, ModelRoutine};

/// A (routine id, lowercased record variable) pair.
type Key = (String, String);

/// Why a pair may persist: a persisting operation of its own, or a call that hands the record to a pair that
/// may.
enum Witness {
    Op {
        routine: String,
        op: String,
    },
    Hop {
        routine: String,
        site: String,
        next: Key,
    },
}

pub(super) struct RecordPersists {
    persists: HashMap<Key, Witness>,
}

impl RecordPersists {
    /// Every row of the model in its own order (Fable r1: a hash map's order picked the witness, so the evidence
    /// path changed from run to run), each `#if` arm included (its row owns its operations and sites). The queue
    /// is a stack, so of two witnesses for one pair the one queued last wins: a hop found while propagating beats
    /// the pair's own seeded operation (`TwoWitnessWrite` cites the helper's `Modify`).
    pub(super) fn build(model: &Model, ctx: &DetectorContext) -> Self {
        // sol r1 (2): a routine split by `#if` keeps one id over its arm rows, so a write in one arm and a
        // caller or trigger in another could join under one key though no build runs both: such a routine
        // proves nothing.
        let rows = crate::program::model::projection::RowsOfId::build(&model.workspace.routines);
        let usable =
            |r: &ModelRoutine| r.body_available && !r.parse_incomplete && !rows.is_collided(&r.id);
        let mut queue: Vec<(Key, Witness)> = Vec::new();
        // callee pair → the caller pairs (with the call site) that hand it their record.
        let mut callers: HashMap<Key, Vec<(Key, String)>> = HashMap::new();
        let mut resets = Resets::default();
        // (object id, lowercased name) → the object's procedures run on a record (a receiver row), for a bare
        // call under `with` the resolver leaves unresolved.
        let mut own_procedures: HashMap<(&str, String), Vec<&ModelRoutine>> = HashMap::new();
        for p in model.workspace.routines.iter().filter(|p| usable(p)) {
            if p.kind == "procedure" && receiver_name_lc(p).is_some() {
                own_procedures
                    .entry((p.object_id.as_str(), p.name.fold_identifier()))
                    .or_default()
                    .push(p);
            }
        }
        let bare_unresolved: std::collections::HashSet<&str> = model
            .calls
            .kept_edges()
            .iter()
            .filter(|e| e.resolution == Resolution::Unknown(UnknownReason::BareUnresolved))
            .map(|e| e.callsite_id.as_str())
            .collect();
        for r in model.workspace.routines.iter().filter(|r| usable(r)) {
            for op in &r.record_operations {
                let var = op.record_variable_name.fold_identifier();
                if crate::engine::record_state::l4_role(&op.op) == "persistsCurrent"
                    && !resets.before(ctx, r, &var, &op.source_anchor)
                    && !op_never_runs(r, ctx, op)
                {
                    queue.push((
                        (r.id.clone(), var),
                        Witness::Op {
                            routine: r.id.clone(),
                            op: op.id.clone(),
                        },
                    ));
                }
            }
            for cs in &r.call_sites {
                // sol r1 (1): a call no path reaches hands nothing on (`Error('x'); SaveMe();`).
                if r.site_is_dead_marked(cs.control_context.as_deref()) {
                    continue;
                }
                // A table procedure run on a record: `V.Proc()`, or a bare `Proc()` on the caller's own `Rec`.
                let on = match &cs.callee {
                    PCallee::Member { receiver, .. } => {
                        Some(receiver.trim_matches('"').fold_identifier())
                    }
                    // A write is a "maybe": inside `with X do` the bare call may still run on `Rec` (`with Rec do
                    // SaveMe();`), so it is followed; `bare_call_record`'s `with` answer serves loads only.
                    PCallee::Bare { .. } => receiver_name_lc(r),
                    _ => None,
                };
                // ENG-835: `NotKept` (dependency code) has no edge: no callee, proves nothing.
                let edge = ctx.site_edges.get(r, cs).edge();
                let callees: Vec<&ModelRoutine> = match (edge, &cs.callee) {
                    (Some(e), _) if e.resolution == Resolution::Resolved => {
                        let callee = match &e.target {
                            CallTarget::One(to) => ctx.routine_by_id.get(to.as_str()).copied(),
                            // `SiteEdges` holds edges with one target only.
                            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
                        };
                        callee.filter(|c| usable(c)).into_iter().collect()
                    }
                    // ENG-508 (orchestrator ruling, after ENG-595): a bare call under `with` whose name the
                    // calling object declares is left unresolved (`WithScopeGuard`: AL binds the name to the
                    // `with` target's members first). It may still run the own procedure on `Rec`, so it is a
                    // maybe-write. The model edge does not keep the reason (`program_calls::map_unknown` folds
                    // `WithScopeGuard` into `BareUnresolved`), so the route is told by its three conditions: under
                    // `with`, `BareUnresolved`, and the own object declares the name (the lookup is empty
                    // otherwise). shortcut: `with Other do SaveMe()` counts too, until ENG-576 binds the name
                    // through the `with` target's members.
                    // The context's edge map keeps targeted edges only, so the unresolved one is read from the
                    // model's edges.
                    (None, PCallee::Bare { name })
                        if cs.under_with() && bare_unresolved.contains(cs.id.as_str()) =>
                    {
                        own_procedures
                            .get(&(r.object_id.as_str(), name.fold_identifier()))
                            .cloned()
                            .unwrap_or_default()
                    }
                    _ => Vec::new(),
                };
                for c in callees {
                    // sol r1 (4): one record handed to two `var` parameters is one record under two names; the
                    // callee may load it through one and write it through the other, which the per-parameter
                    // summary cannot see. Such a source is handed nothing. Fable r3 (P2-B): the receiver of a
                    // table procedure is a name too (`LoadAndSave(Rec)` loads `O`, writes `Rec`). ENG-243: a
                    // by-value RecordRef the callee does not rebind shares its record too, so it is one of these
                    // names. That arm reaches no finding today: the chain starts at a `Record` (a trigger's or
                    // subscriber's `Rec`), which cannot bind a RecordRef parameter.
                    let by_var: Vec<Option<String>> = cs
                        .argument_bindings
                        .iter()
                        .enumerate()
                        .map(|(i, b)| {
                            binding_source(r, cs, i).filter(|s| shares_argument(ctx, r, s, c, b))
                        })
                        .collect();
                    // A table procedure run on a record: `V.Proc()`, or a bare `Proc()` on the caller's own `Rec`.
                    let run_on = on.clone().filter(|_| receiver_name_lc(c).is_some());
                    // The reload check last: it scans the routine's call sites (Fable r2: first, it ran for every
                    // resolved call, quadratic in a routine's call sites).
                    if let Some(on) = run_on.clone()
                        && let Some(n) = receiver_name_lc(c)
                        && !by_var.iter().flatten().any(|s| *s == on)
                        && !resets.before(ctx, r, &on, &cs.source_anchor)
                    {
                        callers
                            .entry((c.id.clone(), n))
                            .or_default()
                            .push(((r.id.clone(), on), cs.id.clone()));
                    }
                    for (i, b) in cs.argument_bindings.iter().enumerate() {
                        let Some(source) = by_var[i].clone() else {
                            continue;
                        };
                        if by_var.iter().flatten().filter(|s| **s == source).count() > 1
                            || run_on.as_ref() == Some(&source)
                        {
                            continue;
                        }
                        if resets.before(ctx, r, &source, &cs.source_anchor) {
                            continue;
                        }
                        if let Some(p) = c.variables.own().iter().find(|v| {
                            v.is_parameter && v.parameter_index == Some(b.parameter_index)
                        }) {
                            callers
                                .entry((c.id.clone(), p.name.fold_identifier()))
                                .or_default()
                                .push(((r.id.clone(), source), cs.id.clone()));
                        }
                    }
                }
            }
        }
        let mut persists: HashMap<Key, Witness> = HashMap::new();
        while let Some((k, w)) = queue.pop() {
            if persists.contains_key(&k) {
                continue;
            }
            if let Some(cs) = callers.get(&k) {
                for (caller, site) in cs {
                    if !persists.contains_key(caller) {
                        queue.push((
                            caller.clone(),
                            Witness::Hop {
                                routine: caller.0.clone(),
                                site: site.clone(),
                                next: k.clone(),
                            },
                        ));
                    }
                }
            }
            persists.insert(k, w);
        }
        Self { persists }
    }

    /// The evidence steps from `key` to the persisting operation, `None` when it may not persist.
    fn path(&self, ctx: &DetectorContext, key: &Key) -> Option<Vec<EvidenceStep>> {
        let mut steps = Vec::new();
        let mut k = key;
        loop {
            match self.persists.get(k)? {
                Witness::Op { routine, op } => {
                    let r = ctx.routine_for_site(routine, op)?;
                    let o = r.record_operations.iter().find(|o| &o.id == op)?;
                    steps.push(EvidenceStep {
                        routine_id: routine.clone(),
                        operation_id: Some(op.clone()),
                        callsite_id: None,
                        loop_id: None,
                        source_anchor: anchor_of(&o.source_anchor, r),
                        note: format!("{} writes {}", o.op, o.record_variable_name),
                    });
                    return Some(steps);
                }
                Witness::Hop {
                    routine,
                    site,
                    next,
                } => {
                    let r = ctx.routine_for_site(routine, site)?;
                    let cs = r.call_sites.iter().find(|c| &c.id == site)?;
                    let to = ctx
                        .routine_by_id
                        .get(next.0.as_str())
                        .map_or(next.0.as_str(), |c| c.name.as_str());
                    steps.push(EvidenceStep {
                        routine_id: routine.clone(),
                        operation_id: None,
                        callsite_id: Some(site.clone()),
                        loop_id: None,
                        source_anchor: anchor_of(&cs.source_anchor, r),
                        note: format!("hands the record to {to}, which may write it"),
                    });
                    k = next;
                }
            }
        }
    }
}

/// Where each (routine, record variable) is first put in another state, by source order: a `record_state` text
/// load, `TransferFields` or `Copy` on it, a call that may load it (`call_site_loads`: a loading platform method,
/// a helper that loads its `var` parameter, a table procedure that loads its `Rec`), a firm `Clear` of it (sol r1
/// (5): a reset, as d11's own `record_loaded` reads it), or a whole-record assignment to it. A write after that
/// saves another state than the record the routine was handed (`if Rec.Find() then Rec.Modify()` in an
/// OnValidate), so it proves nothing. Source order, not paths (Fable r1): `if C then Rec.Find(); Rec.Modify()`
/// counts as reloaded too, the silent direction. Each pair's routine is scanned once (sol r1 (8): a scan per
/// candidate write was quadratic in a routine's operations).
#[derive(Default)]
struct Resets {
    first: HashMap<Key, Option<PAnchor>>,
}

impl Resets {
    fn before(
        &mut self,
        ctx: &DetectorContext,
        routine: &ModelRoutine,
        var_lc: &str,
        at: &PAnchor,
    ) -> bool {
        self.first
            .entry((routine.id.clone(), var_lc.to_string()))
            .or_insert_with(|| first_reset(ctx, routine, var_lc))
            .as_ref()
            .is_some_and(|f| before_anchor(f, at))
    }
}

/// The earliest anchor at which `routine` resets `var_lc` (see [`Resets`]).
fn first_reset(ctx: &DetectorContext, routine: &ModelRoutine, var_lc: &str) -> Option<PAnchor> {
    let ops = routine.record_operations.iter().filter(|o| {
        // `walk_loads`: the text loads plus `TransferFields` and `Copy`.
        crate::engine::record_state::walk_loads(&o.op)
            && o.record_variable_name.eq_fold_identifier(var_lc)
    });
    let assigns = routine.var_assignments.iter().filter(|a| {
        // A field write (`X.R := 1`, `lhs_name` then the member's name) is no whole-record assignment.
        !a.lhs_is_member && a.lhs_name.eq_fold_identifier(var_lc)
    });
    let calls = routine
        .call_sites
        .iter()
        .filter(|cs| call_site_loads(ctx, routine, cs, var_lc) || firm_clear_of(cs, var_lc));
    ops.map(|o| &o.source_anchor)
        .chain(assigns.map(|a| &a.source_anchor))
        .chain(calls.map(|cs| &cs.source_anchor))
        .fold(None::<&PAnchor>, |first, a| match first {
            Some(f) if !before_anchor(a, f) => Some(f),
            _ => Some(a),
        })
        .cloned()
}

/// A firm `Clear(V)` of `var_lc` (the predicate of `record_loaded`'s reset rule, ENG-382).
fn firm_clear_of(cs: &PCallSite, var_lc: &str) -> bool {
    matches!(&cs.callee, PCallee::Bare { name } if name.eq_fold_identifier("clear"))
        && cs.platform_firm()
        && cs.argument_texts.iter().any(|t| {
            crate::record_ops::receiver_key_text(t)
                .trim_matches('"')
                .fold_identifier()
                == var_lc
        })
}

/// The routes a record operation runs (its trigger and table-event edges), by operation id, for the
/// operations in `wanted` only.
pub(super) fn routes_by_op<'m>(
    model: &'m Model,
    wanted: &std::collections::HashSet<&str>,
) -> HashMap<&'m str, Vec<&'m CallEdge>> {
    let mut out: HashMap<&str, Vec<&CallEdge>> = HashMap::new();
    if wanted.is_empty() {
        return out;
    }
    // ENG-835: kept callers only. A dependency routine's operation (not kept in a cut model) gets
    // no route, so no finding: its `Validate` is void, never "writes nothing" read as a fact.
    for e in model.calls.kept_edges() {
        if matches!(
            e.dispatch_kind,
            DispatchKind::ImplicitTrigger | DispatchKind::TableEvent
        ) && wanted.contains(e.operation_id.as_str())
        {
            match &e.target {
                CallTarget::One(_) => out.entry(e.operation_id.as_str()).or_default().push(e),
                // The table is not known, or (ENG-1227) the record isn't surely stored: d11 judges neither.
                CallTarget::OneOf { .. } | CallTarget::NotKnown => {}
            }
        }
    }
    out
}

/// The first route of a `Validate` that may write the validated record, with its evidence steps: a field
/// trigger writing its own `Rec`, or a validate-event subscriber writing its `var Rec` parameter. Routes in
/// edge order, which is sorted by target.
pub(super) fn validate_write_path(
    ctx: &DetectorContext,
    persists: &RecordPersists,
    routes: &[&CallEdge],
) -> Option<Vec<EvidenceStep>> {
    let target = |e: &&CallEdge| {
        let t = match &e.target {
            CallTarget::One(to) => *ctx.routine_by_id.get(to.as_str())?,
            // Not among the routes (above).
            CallTarget::OneOf { .. } | CallTarget::NotKnown => return None,
        };
        let var = match e.dispatch_kind {
            DispatchKind::ImplicitTrigger => receiver_name_lc(t)?,
            _ => t
                .parameters
                .iter()
                .find(|p| p.is_var && p.is_record && p.name.eq_fold_identifier("Rec"))?
                .name
                .fold_identifier(),
        };
        Some((t, var))
    };
    // sol r1 (3): the stages run in turn on one record (OnBeforeValidate subscribers, the trigger, OnAfter
    // subscribers), so another stage that may load it may change what the writing stage writes: then that stage
    // proves nothing. The writing stage's own reloads are its witness walk's (`Resets`). Fable r3 (P2-A): "may
    // load" is any reset `Resets` credits (a bare reloading call, `Copy`, a whole-record assignment), not only
    // the load summary.
    let stages: Vec<_> = routes.iter().filter_map(target).collect();
    stages.iter().enumerate().find_map(|(i, (t, var))| {
        let other_loads = stages.iter().enumerate().any(|(j, (o, ov))| {
            j != i && (callee_loads_param(ctx, o, ov) || first_reset(ctx, o, ov).is_some())
        });
        if other_loads {
            return None;
        }
        persists.path(ctx, &(t.id.clone(), var.clone()))
    })
}
