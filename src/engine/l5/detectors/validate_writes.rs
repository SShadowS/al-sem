//! ENG-499: does a `Validate` write its record? `Validate` writes no row itself (ENG-185), but the field's
//! `OnValidate` runs on the caller's record in memory and may write it (`Modify()`, directly, through a
//! helper it hands `Rec` to by `var`, or through a table procedure it calls on `Rec`), and so may a
//! subscriber of the table's validate events through its `var Rec`. On a record that was never loaded that
//! write saves a row built from defaults: d11 reports the `Validate` then.
//!
//! [`RecordPersists`] answers "may routine R persist its record variable V" (`record_state::l4_role` =
//! `persistsCurrent`: `Modify`, `Insert`, `Rename`) for every (routine, variable) pair at once: the direct
//! persists, propagated backwards over a resolved by-`var` binding and a resolved table procedure called on
//! a record, bare or as `V.Proc()`. A worklist, so cycle-safe with no depth bound, as
//! `record_loaded::param_loads`. A "may" fact: branching is ignored. Every uncertainty (no body, an
//! incomplete parse, an unresolved callee, a by-value argument) proves nothing, so no finding.

use std::collections::HashMap;

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{
    anchor_of, before_anchor, binding_source, receiver_name_lc, receiver_procedure, takes_by_var,
};
use crate::engine::l5::finding::EvidenceStep;
use crate::program::body::features::{PAnchor, PCallee};
use crate::program::model::calls::CallEdge;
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
    pub(super) fn build(ctx: &DetectorContext) -> Self {
        let usable = |r: &ModelRoutine| r.body_available && !r.parse_incomplete;
        let mut queue: Vec<(Key, Witness)> = Vec::new();
        // callee pair → the caller pairs (with the call site) that hand it their record.
        let mut callers: HashMap<Key, Vec<(Key, String)>> = HashMap::new();
        for r in ctx.routine_by_id.values().filter(|r| usable(r)) {
            for op in &r.record_operations {
                let var = op.record_variable_name.fold_identifier();
                if crate::engine::record_state::l4_role(&op.op) == "persistsCurrent"
                    && !reloaded_before(r, &var, &op.source_anchor)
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
                // A table procedure run on a record: `V.Proc()`, or a bare `Proc()` on the caller's own `Rec`.
                let on = match &cs.callee {
                    PCallee::Member { receiver, .. } => {
                        Some(receiver.trim_matches('"').fold_identifier())
                    }
                    PCallee::Bare { .. } => receiver_name_lc(r),
                    _ => None,
                };
                if let Some(on) = on
                    && !reloaded_before(r, &on, &cs.source_anchor)
                    && let Some(c) = receiver_procedure(ctx, cs).filter(|c| usable(c))
                    && let Some(n) = receiver_name_lc(c)
                {
                    callers
                        .entry((c.id.clone(), n))
                        .or_default()
                        .push(((r.id.clone(), on), cs.id.clone()));
                }
                let Some(c) = ctx
                    .resolved_call_edge_by_callsite
                    .get(&cs.id)
                    .filter(|e| e.resolution == Resolution::Resolved)
                    .and_then(|e| e.to.as_deref())
                    .and_then(|to| ctx.routine_by_id.get(to))
                    .filter(|c| usable(c))
                else {
                    continue;
                };
                for (i, b) in cs.argument_bindings.iter().enumerate() {
                    let Some(source) = binding_source(cs, i) else {
                        continue;
                    };
                    if !takes_by_var(c, b) {
                        continue;
                    }
                    if reloaded_before(r, &source, &cs.source_anchor) {
                        continue;
                    }
                    if let Some(p) =
                        c.variables.own().iter().find(|v| {
                            v.is_parameter && v.parameter_index == Some(b.parameter_index)
                        })
                    {
                        callers
                            .entry((c.id.clone(), p.name.fold_identifier()))
                            .or_default()
                            .push(((r.id.clone(), source), cs.id.clone()));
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

/// Whether `routine` loads record `var_lc` (lowercased) before `at` (a `record_state` text load, by source
/// order): a write after it saves the row read from the database, not the record the routine was handed
/// (`if Rec.Find() then Rec.Modify()` in an OnValidate).
fn reloaded_before(routine: &ModelRoutine, var_lc: &str, at: &PAnchor) -> bool {
    routine.record_operations.iter().any(|o| {
        crate::engine::record_state::text_loads(&o.op)
            && o.record_variable_name.eq_fold_identifier(var_lc)
            && before_anchor(&o.source_anchor, at)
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
    for e in &model.calls.edges {
        if matches!(
            e.dispatch_kind,
            DispatchKind::ImplicitTrigger | DispatchKind::TableEvent
        ) && e.to.is_some()
            && wanted.contains(e.operation_id.as_str())
        {
            out.entry(e.operation_id.as_str()).or_default().push(e);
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
    routes.iter().find_map(|e| {
        let to = e.to.as_deref()?;
        let t = *ctx.routine_by_id.get(to)?;
        let var = match e.dispatch_kind {
            DispatchKind::ImplicitTrigger => receiver_name_lc(t)?,
            _ => t
                .parameters
                .iter()
                .find(|p| p.is_var && p.is_record && p.name.eq_fold_identifier("Rec"))?
                .name
                .fold_identifier(),
        };
        persists.path(ctx, &(to.to_string(), var))
    })
}
