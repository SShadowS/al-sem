//! D69 — `FindFirst` before a `Next` loop (ENG-719, CentralGauge Q-3 (d)). A
//! `repeat .. until R.Next() = 0` loop that starts from `R.FindFirst()`: `FindFirst` fetches one
//! row, so the loop's `Next` calls fetch the rest one by one, where `FindSet` fetches them in one go.
//!
//! **Pairing** is by tree parentage in the statement tree, never "the nearest FindFirst" by line:
//! the loop's own advance is proven by `PLoop::exhausting_advance` (its `until` exhausts the
//! record's cursor), and the `FindFirst` on the SAME record is either
//! - (a) the statement right before the loop at the same level, as a bare statement
//!   (`R.FindFirst(); repeat .. until R.Next() = 0;`), or
//! - (b) the whole condition of the `if` whose then-branch is exactly the loop
//!   (`if R.FindFirst() then repeat .. until R.Next() = 0;`).
//!
//! `FindLast` is not a form: with `Next()` it walks off the end after one row. Known temporary
//! records are skipped (`tempRecord`): an in-memory table fetches nothing.
//!
//! **Overlap.** CodeCop AA0233 reports the same shape; the `overlapsRule` tag is added with
//! ENG-718's table.

use std::collections::HashMap;

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{anchor_of, is_known_temp, lower_if_expected_temporary};
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, id_list};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{PCFNNode, PLoop};
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    Model, ModelRecordOperation, ModelRoutine, table_by_id_preferring_real,
};

pub(crate) const DETECTOR: &str = "d69-findfirst-before-next-loop";

/// A `FindFirst` paired with the loop it starts: (FindFirst op id, loop).
type Pair<'r> = (String, &'r PLoop);

/// The routine's facts the pairing reads.
struct Cx<'r> {
    ops: HashMap<&'r str, &'r ModelRecordOperation>,
    /// Each exhausting `repeat` loop by the id of its own `Next`.
    loops_by_next: HashMap<&'r str, &'r PLoop>,
}

impl<'r> Cx<'r> {
    /// The loop `n` is, when it is a `repeat` whose `until` holds its own exhausting `Next`.
    fn exhausting_loop(&self, n: &PCFNNode) -> Option<&'r PLoop> {
        if n.kind != "repeat" {
            return None;
        }
        n.condition_leaves.as_deref()?.iter().find_map(|l| {
            (l.kind == "op")
                .then_some(l.operation_id.as_deref())
                .flatten()
                .and_then(|id| self.loops_by_next.get(id).copied())
        })
    }

    /// The `FindFirst` operation that leaf `l` is, when it starts loop `lp` (the same record).
    fn find_first_for(&self, l: &PCFNNode, lp: &PLoop) -> Option<String> {
        if l.kind != "op" {
            return None;
        }
        let op = self.ops.get(l.operation_id.as_deref()?)?;
        let next = self.ops.get(lp.exhausting_advance.as_ref()?.1.as_str())?;
        (op.op == "FindFirst"
            && op
                .record_variable_name
                .eq_fold_identifier(&next.record_variable_name))
        .then(|| op.id.clone())
    }

    /// Every pair under `list`, a sibling list of the tree.
    fn pairs(&self, list: &[PCFNNode], out: &mut Vec<Pair<'r>>) {
        for (i, n) in list.iter().enumerate() {
            // (a) a bare `R.FindFirst();` right before the loop.
            if let Some(lp) = self.exhausting_loop(n)
                && let Some(prev) = i.checked_sub(1).map(|p| &list[p])
                && let Some(ff) = self.find_first_for(prev, lp)
            {
                out.push((ff, lp));
            }
            // (b) `if R.FindFirst() then <the loop>`: the found branch is exactly the loop.
            if n.kind == "if"
                && let Some([leaf]) = n.condition_leaves.as_deref()
                && leaf.missed_on() == Some((false, true))
                && let Some([then_block]) = n.children.as_deref()
                && let Some([only]) = then_block.children.as_deref()
                && let Some(lp) = self.exhausting_loop(only)
                && let Some(ff) = self.find_first_for(leaf, lp)
            {
                out.push((ff, lp));
            }
            for c in [&n.children, &n.else_children].into_iter().flatten() {
                self.pairs(c, out);
            }
        }
    }
}

/// The routine's (FindFirst, loop) pairs, sorted by op id.
fn pairs_of(r: &ModelRoutine) -> Vec<Pair<'_>> {
    let Some(tree) = r.statement_tree.as_deref() else {
        return Vec::new();
    };
    let cx = Cx {
        ops: r
            .record_operations
            .iter()
            .map(|o| (o.id.as_str(), o))
            .collect(),
        loops_by_next: r
            .loops
            .iter()
            .filter_map(|l| Some((l.exhausting_advance.as_ref()?.1.as_str(), l)))
            .collect(),
    };
    let mut out = Vec::new();
    cx.pairs(std::slice::from_ref(tree), &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// Whether loop `lp`'s body moves, re-filters or re-keys `var`, its own record (ENG-719 triage:
/// a `RecRef.SetRecFilter()` mid-loop): FindFirst and FindSet are then not shown equivalent. A
/// repositioning record operation (d10's list), a `Next` besides the loop's own advance, or a
/// member call on the record that is not a read-only record method.
fn loop_repositions(r: &ModelRoutine, lp: &PLoop, var: &str) -> bool {
    use crate::engine::l5::detectors::anchor_within;
    use crate::engine::l5::detectors::d10::{READ_ONLY_RECORD_METHODS, REPOSITIONING_OPS};
    use crate::program::body::features::PCallee;
    let own_next = lp.exhausting_advance.as_ref().map(|(_, id)| id.as_str());
    let in_loop = |a: &crate::program::body::features::PAnchor| anchor_within(a, &lp.source_anchor);
    r.record_operations.iter().any(|o| {
        o.record_variable_name.eq_fold_identifier(var)
            && in_loop(&o.source_anchor)
            && (REPOSITIONING_OPS.contains(&o.op.as_str())
                || (o.op == "Next" && Some(o.id.as_str()) != own_next))
    }) || r.call_sites.iter().any(|c| {
        in_loop(&c.source_anchor)
            && matches!(&c.callee, PCallee::Member { receiver, method }
                if receiver.eq_fold_identifier(var)
                    && !READ_ONLY_RECORD_METHODS.contains(&method.fold_identifier().as_str()))
    })
}

pub fn detect_d69(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let tables = table_by_id_preferring_real(&ws.tables);

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_temp = 0u64;
    let mut skipped_repositions = 0u64;
    let mut lowered = 0u64;

    for routine in &ws.routines {
        if resolved.routine_role(routine) != Role::Primary || !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        for (ff_id, lp) in pairs_of(routine) {
            let Some(op) = routine.record_operations.iter().find(|o| o.id == ff_id) else {
                continue;
            };
            candidates += 1;
            if is_known_temp(op, routine) {
                skipped_temp += 1;
                continue;
            }
            if loop_repositions(routine, lp, &op.record_variable_name) {
                skipped_repositions += 1;
                continue;
            }
            let table = op
                .table_id
                .as_deref()
                .and_then(|t| tables.get(t))
                .map_or(op.record_variable_name.as_str(), |t| t.name.as_str());
            let anchor = anchor_of(&op.source_anchor, routine);
            let mut finding = Finding {
                id: format!("d69/{}/{}", routine.id, op.id),
                root_cause_key: format!("d69/{}/{}", routine.id, op.id),
                detector: DETECTOR.to_string(),
                title: "FindFirst before a Next() loop".into(),
                root_cause: format!(
                    "{} starts a Next() loop over {table} with FindFirst: FindSet fetches the \
                     rows in one go.",
                    routine.name
                ),
                severity: "low".to_string(),
                confidence: to_confidence(&[], "likely"),
                primary_location: anchor.clone(),
                evidence_path: vec![
                    EvidenceStep {
                        routine_id: routine.id.clone(),
                        operation_id: Some(op.id.clone()),
                        callsite_id: None,
                        loop_id: None,
                        source_anchor: anchor,
                        note: format!("{}.FindFirst() starts the loop", op.record_variable_name),
                    },
                    EvidenceStep {
                        routine_id: routine.id.clone(),
                        operation_id: None,
                        callsite_id: None,
                        loop_id: Some(lp.id.clone()),
                        source_anchor: anchor_of(&lp.source_anchor, routine),
                        note: format!("loop advanced by {}.Next()", op.record_variable_name),
                    },
                ],
                additional_paths: None,
                affected_objects: id_list(vec![routine.object_id.clone()]),
                affected_tables: id_list(op.table_id.iter().cloned().collect::<Vec<_>>()),
                fix_options: vec![FixOption {
                    description: "Use FindSet".into(),
                    safety: "high".into(),
                }],
                provenance: vec![Evidence {
                    source: "tree-sitter",
                    note: None,
                }],
                actionable_anchor: None,
                fingerprint: None,
                event_kind: None,
                cross_extension_subscribers: None,
                cohort_contexts: None,
                loose_subject: None,
            };
            lowered += u64::from(lower_if_expected_temporary(
                &mut finding,
                [op],
                routine,
                ctx,
                "If a caller passes a real one, the advice applies.",
            ));
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("tempRecord", skipped_temp);
    stats.add_skip("loopRepositions", skipped_repositions);
    // Not skips: emitted, at `info` (d1's `downgradedToInfo` precedent).
    stats.add_skip("expectedTemporaryToInfo", lowered);
    Ok(DetectorOutput::no_diag(findings, stats))
}
