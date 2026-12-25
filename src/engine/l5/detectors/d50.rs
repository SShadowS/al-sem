//! D50 — opt-in. A checked `Codeunit.Run` (its Boolean result used) at which
//! a database write may be pending.
//!
//! **ENG-22 (meaning changed).** d50 used to report "a checked Codeunit.Run
//! performs an implicit commit on successful return" inside a posting span,
//! as if the run committed the caller's writes. BC does the opposite:
//! measured on the BC 28.4 Linux sidecar and confirmed on Windows BC
//! 28.0.54946.56477 (owner, q-20261112T021007-384a506a), a checked run with
//! a write pending raises "An error occurred and the transaction is
//! stopped." at the run itself, which the checked form does not catch (the
//! run does not return `false`), and nothing of the caller's is committed
//! (probe: docs/superpowers/notes/2026-11-11-eng09-checked-run-probe.md).
//! Microsoft Learn ("Codeunit.Run(Integer [, var Record]) Method"): "If
//! you're already in a transaction you must commit first before calling
//! Codeunit.Run". The owner kept the id and changed the finding to that
//! error (q-20261112T025612-62a3ca62); the finding id carries
//! `pending-write`, so a suppression or baseline of the old claim does not
//! carry over.
//!
//! Fires per checked-run seed of `transaction_spans` whose span leaves a
//! physical table write pending at the run
//! (`TransactionSpan::pending_physical_tables`, read in statement order by
//! [`crate::engine::l5::pending_writes`]). A routine-level approximation:
//! the span's callers are every caller in the transaction, not one route.
//! `prove … throws-error` rules the same error per route
//! (`LiteralReach::run_error_verdict`).
//!
//! **ENG-480.** A table marked inconsistent by `Consistent(false)` and not cleared is pending
//! too (`pending_writes::PENDING_INCONSISTENT`, in `pending_other`). A checked run whose target
//! may END with a table marked raises too (probe row I); not reported yet (ENG-562: the mark's
//! reach is argument-insensitive, ENG-564). A `Commit()` while a table is marked raises the
//! same error; that is not reported yet (ENG-524).

use std::collections::HashSet;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FixOption, SourceAnchor, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::engine::l5::transaction_spans::{SeedKind, TransactionSpan};
use crate::program::model::workspace::{Model, ModelRoutine};

pub(crate) const DETECTOR: &str = "d50-checked-run-implicit-commit";

/// Build a `SourceAnchor` from a routine's `PAnchor`.
fn routine_anchor(r: &ModelRoutine) -> SourceAnchor {
    anchor_of(&r.source_anchor, r)
}

/// Anchor: the run's call site when known, else the routine header.
fn run_anchor(
    ctx: &DetectorContext,
    span: &TransactionSpan,
    seed_routine: &ModelRoutine,
) -> SourceAnchor {
    span.seed_callsite_id
        .as_deref()
        .and_then(|cs_id| ctx.call_site_by_id.get(cs_id))
        .map_or_else(
            || routine_anchor(seed_routine),
            |cs| SourceAnchor {
                source_unit_id: cs.source_anchor.source_unit_id.to_string(),
                start_line: cs.source_anchor.start_line,
                start_column: cs.source_anchor.start_column,
                end_line: cs.source_anchor.end_line,
                end_column: cs.source_anchor.end_column,
                enclosing_routine_id: seed_routine.id.clone(),
                syntax_kind: cs.source_anchor.syntax_kind.to_string(),
                normalized_text_hash: None,
                leading_context_hash: None,
                trailing_context_hash: None,
            },
        )
}

pub fn detect_d50(
    _resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_clean = 0u64;

    for span in &ctx.transaction_spans {
        if span.seed_kind != SeedKind::CheckedRunImplicit {
            continue;
        }
        let Some(seed_routine) = ctx.routine_by_id.get(span.commit_routine_id.as_str()) else {
            continue;
        };
        candidates_considered += 1;
        // ENG-24: a write with no physical table to name (a LockTable, a write
        // whose table does not resolve) is pending too.
        if span.pending_physical_tables.is_empty() && span.pending_other.is_empty() {
            skipped_clean += 1;
            continue;
        }

        let callsite_anchor = run_anchor(ctx, span, seed_routine);

        // The writer: a span member that writes before its call toward the
        // run (the first by id), else the run's own routine.
        let writer = span
            .pending_physical_by_routine
            .iter()
            .find(|&(_, &n)| n > 0)
            .and_then(|(id, _)| ctx.routine_by_id.get(id.as_str()))
            .copied()
            .unwrap_or(seed_routine);
        let tables = span
            .pending_physical_tables
            .iter()
            .map(|t| {
                let name = ctx
                    .table_by_id
                    .get(t.as_str())
                    .map_or(t.as_str(), |m| m.name.as_str());
                // ENG-24: written only by another callee of a dispatch.
                if span.pending_order_unknown_tables.contains(t) {
                    format!("{name} (order unknown)")
                } else {
                    name.to_string()
                }
            })
            .chain(span.pending_other.iter().cloned())
            .collect::<Vec<_>>()
            .join(", ");
        let mut evidence_path = Vec::new();
        if writer.id != seed_routine.id {
            evidence_path.push(EvidenceStep {
                routine_id: writer.id.clone(),
                operation_id: None,
                callsite_id: None,
                loop_id: None,
                source_anchor: routine_anchor(writer),
                note: format!(
                    "{} may write before the run, and no Commit() ends it",
                    writer.name
                ),
            });
        }
        evidence_path.push(EvidenceStep {
            routine_id: seed_routine.id.clone(),
            operation_id: None,
            callsite_id: span.seed_callsite_id.clone(),
            loop_id: None,
            source_anchor: callsite_anchor.clone(),
            note: format!(
                "checked Codeunit.Run in {} with a write that may be pending ({tables}): \
                 BC raises an error at the run",
                seed_routine.name
            ),
        });

        // ENG-480 (sol r1 P1-5): a mark is no write. Its run raises its own error (probe row A),
        // and a Commit() while it is open raises too (row E): only clearing it helps.
        let marked = span
            .pending_other
            .iter()
            .any(|o| o == crate::engine::l5::pending_writes::PENDING_INCONSISTENT);
        let mark_only =
            marked && span.pending_physical_tables.is_empty() && span.pending_other.len() == 1;
        const MARK_CAUSE: &str = "With a table marked inconsistent by Consistent(false), BC raises \
             \"The transaction cannot be completed because it will cause inconsistencies in the \
             <table> table.\" at the run itself, and a Commit() before the run raises it too \
             (measured on BC 28.4).";
        let mut root_cause = if mark_only {
            format!(
                "A Codeunit.Run whose Boolean result is used in {} runs while a mark may be open \
                 ({tables}) and not cleared. {MARK_CAUSE} The checked form \
                 does not catch it (the run does not return false). Routine-level approximation: \
                 the mark may be open on some callers' routes only.",
                seed_routine.name
            )
        } else {
            let mut c = format!(
                "A Codeunit.Run whose Boolean result is used in {} runs while a database write may \
                 be pending ({tables}). A checked run needs a clean transaction: with a write \
                 pending, BC raises \"An error occurred and the transaction is stopped.\" at the run \
                 itself, the checked form does not catch it (the run does not return false), and \
                 nothing of the caller's is committed (measured on BC 28). Routine-level \
                 approximation: the writes may be pending on some callers' routes only.",
                seed_routine.name
            );
            if marked {
                c.push(' ');
                c.push_str(MARK_CAUSE);
            }
            c
        };
        // ENG-762: tables the list above does not hold, for that reason alone.
        match span.pending_arm_unlisted {
            0 => {}
            n => root_cause.push_str(&format!(
                " Through a configured workflow (Workflow Response Handling) up to {n} more {} \
                 may be pending, not listed.",
                if n == 1 { "table" } else { "tables" }
            )),
        }
        let mark_fix = FixOption {
            description: "Clear the mark before the checked run: Consistent(true) on the same \
                          record variable that called Consistent(false)."
                .into(),
            safety: "low".into(),
        };
        let write_fix = FixOption {
            description: "Commit() before the checked run when the writes before it may be \
                          committed, or move the writes after the run."
                .into(),
            safety: "low".into(),
        };
        let fix_options = match (mark_only, marked) {
            (true, _) => vec![mark_fix],
            (false, true) => vec![mark_fix, write_fix],
            (false, false) => vec![write_fix],
        };

        let mut affected_objects = vec![seed_routine.object_id.clone(), writer.object_id.clone()];
        affected_objects.sort();
        affected_objects.dedup();

        // ENG-22: a new id (and so a new fingerprint) for the new meaning.
        let id = format!("d50/pending-write/{}", span.commit_operation_id);
        let mut finding = Finding {
            id: id.clone(),
            root_cause_key: id,
            detector: DETECTOR.to_string(),
            title: if mark_only {
                "Checked Codeunit.Run with a table marked inconsistent raises an error".into()
            } else {
                "Checked Codeunit.Run with a write pending raises an error".into()
            },
            root_cause,
            severity: "medium".into(),
            confidence: to_confidence(&[], "possible"),
            primary_location: callsite_anchor,
            evidence_path,
            additional_paths: None,
            affected_objects: id_list(affected_objects),
            affected_tables: id_list(span.pending_physical_tables.clone()),
            fix_options,
            provenance: vec![Evidence {
                source: "tree-sitter",
                note: None,
            }],
            actionable_anchor: None,
            fingerprint: None,
            event_kind: None,
            cross_extension_subscribers: None,
            cohort_contexts: None,
            // ENG-154: a constant subject; the tables are the span's pending set (d9's doc).
            loose_subject: Some(crate::engine::l5::finding::LooseSubject {
                object_id: None,
                key: "d50/pending-write".to_string(),
                own_table: false,
            }),
        };
        finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
        findings.push(finding);
    }

    // Dedupe by id (same checked-run call site → one finding).
    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let mut seen: HashSet<String> = HashSet::new();
    let emitted: Vec<Finding> = findings
        .into_iter()
        .filter(|f| seen.insert(f.id.clone()))
        .collect();

    let count = emitted.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, count);
    stats.add_skip("no-write-pending", skipped_clean);
    Ok(DetectorOutput {
        findings: emitted,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::engine::l4::combined_graph::PrimaryGraph;
    use crate::engine::l5::detector_context::{DetectorArtifacts, detector_context};
    use crate::engine::l5::test_support::{empty_artifacts, routine};
    use crate::engine::l5::transaction_spans::TransactionSpan;
    use crate::program::model::workspace::ModelEntities;

    fn span(seed: &str, pending: &[&str]) -> TransactionSpan {
        TransactionSpan {
            seed_kind: SeedKind::CheckedRunImplicit,
            seed_commit: crate::engine::l5::commit_scope::N,
            commit_operation_id: format!("{seed}/cs0"),
            seed_callsite_id: Some(format!("{seed}/cs0")),
            commit_routine_id: seed.to_string(),
            routines_in_span: vec![seed.to_string()],
            writes_tables: pending.iter().map(|s| s.to_string()).collect(),
            writes_physical_tables_count: pending.len(),
            publishes_events: vec![],
            span_roots: vec![seed.to_string()],
            coverage_complete: true,
            pending_physical_tables: pending.iter().map(|s| s.to_string()).collect(),
            pending_order_unknown_tables: vec![],
            pending_other: vec![],
            pending_by_arm: false,
            pending_arm_unlisted: 0,
            pending_arm_tables: vec![],
            pending_in_buffer: false,
            pending_events: vec![],
            pending_physical_by_routine: Default::default(),
        }
    }

    /// ENG-22: d50 fires on a checked run at which a write may be pending,
    /// with the error's meaning and a `pending-write` id; a run with no
    /// write pending (the old claim's other case) is no finding.
    ///
    /// Break: drop the `pending_physical_tables.is_empty()` skip → "Clean"
    /// is reported too.
    #[test]
    fn fires_only_where_a_write_may_be_pending() {
        let routines = vec![routine("dirty", "procedure"), routine("clean", "procedure")];
        let art = DetectorArtifacts {
            transaction_spans: vec![span("dirty", &["t/A"]), span("clean", &[])],
            ..empty_artifacts(
                PrimaryGraph {
                    nodes: vec![],
                    edges_by_from: HashMap::new(),
                    edges_from_order: vec![],
                    uncertainty_edges: vec![],
                    collided_site_callee: HashMap::new(),
                },
                HashMap::new(),
            )
        };
        let resolved = Model {
            workspace: ModelEntities {
                objects: vec![],
                tables: vec![],
                routines,
            },
            root_classifications: vec![],
            primary_app: None,
            infra_diagnostics: Vec::new(),
            roots_config_gaps: Vec::new(),
            workspace_diagnostics: Vec::new(),
            dependency_diagnostics: Vec::new(),
            dependency_package_not_loaded: false,
            friended_apps: Default::default(),
            declared: Default::default(),
            no_implicit_with_apps: Default::default(),
            table_scope: None,
            calls: std::sync::Arc::new(crate::program::model::calls::ResolvedCalls::new(
                Vec::new(),
                crate::program::model::calls::Coverage::Complete,
            )),
            events: Default::default(),
            page_ui_blocked: Default::default(),
        };
        let ctx = detector_context(&resolved, &art, None, None);
        let out = detect_d50(&resolved, &ctx).unwrap();
        assert_eq!(out.findings.len(), 1, "{:#?}", out.findings);
        let f = &out.findings[0];
        assert_eq!(f.id, "d50/pending-write/dirty/cs0");
        assert!(
            f.root_cause
                .contains("An error occurred and the transaction is stopped.")
        );
        assert!(!f.root_cause.contains("implicit commit"));
    }
}
